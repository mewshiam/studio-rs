use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use protocol::{read_frame, write_frame, ClientMessage, NodeStateSnapshot, ServerMessage};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tracing::{info, warn};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionStatus {
    Disconnected,
    Connecting,
    Connected,
    AuthFailed(String),
}

#[derive(Debug, Clone)]
pub struct PreviewPacket {
    pub width: u32,
    pub height: u32,
    pub jpeg_bytes: Vec<u8>,
    pub seq: u64,
}

#[derive(Default)]
struct SharedClientState {
    status: Option<ConnectionStatus>,
    latest_state: Option<NodeStateSnapshot>,
    latest_preview: Option<PreviewPacket>,
    incoming_events: VecDeque<ServerMessage>,
    preview_seq: u64,
    rtt_ms: f32,
}

pub struct OperatorClient {
    outgoing_tx: mpsc::Sender<ClientMessage>,
    shared: Arc<Mutex<SharedClientState>>,
    stop_tx: tokio::sync::oneshot::Sender<()>,
    _runtime: tokio::runtime::Runtime,
}

impl OperatorClient {
    pub fn connect(addr: String, token: String, client_name: String) -> anyhow::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("operator-net")
            .build()?;

        let (outgoing_tx, mut outgoing_rx) = mpsc::channel::<ClientMessage>(128);
        let shared = Arc::new(Mutex::new(SharedClientState {
            status: Some(ConnectionStatus::Connecting),
            ..Default::default()
        }));
        let shared_c = Arc::clone(&shared);
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel();

        runtime.spawn(async move {
            loop {
                {
                    let mut g = shared_c.lock().unwrap();
                    g.status = Some(ConnectionStatus::Connecting);
                }

                let stream = tokio::select! {
                    _ = &mut stop_rx => break,
                    res = TcpStream::connect(&addr) => res,
                };

                let stream = match stream {
                    Ok(s) => {
                        let _ = s.set_nodelay(true);
                        s
                    }
                    Err(e) => {
                        warn!("Connect to {addr} failed: {e}");
                        {
                            let mut g = shared_c.lock().unwrap();
                            g.status = Some(ConnectionStatus::Disconnected);
                        }
                        tokio::select! {
                            _ = &mut stop_rx => break,
                            _ = tokio::time::sleep(Duration::from_secs(2)) => continue,
                        }
                    }
                };

                let (mut reader, mut writer) = stream.into_split();
                let auth = ClientMessage::Auth {
                    token: token.clone(),
                    client_name: client_name.clone(),
                };
                if write_frame(&mut writer, &auth).await.is_err() {
                    continue;
                }

                match read_frame::<_, ServerMessage>(&mut reader).await {
                    Ok(ServerMessage::AuthResult { ok: true, .. }) => {
                        info!("Authenticated with studio-node at {addr}");
                        shared_c.lock().unwrap().status = Some(ConnectionStatus::Connected);
                    }
                    Ok(ServerMessage::AuthResult { ok: false, error }) => {
                        let msg = error.unwrap_or_else(|| "Rejected".into());
                        warn!("Auth rejected: {msg}");
                        shared_c.lock().unwrap().status = Some(ConnectionStatus::AuthFailed(msg));
                        let _ = stop_rx.await;
                        break;
                    }
                    _ => {
                        shared_c.lock().unwrap().status = Some(ConnectionStatus::Disconnected);
                        tokio::select! {
                            _ = &mut stop_rx => break,
                            _ = tokio::time::sleep(Duration::from_secs(2)) => continue,
                        }
                    }
                }

                let mut ping_interval = tokio::time::interval(Duration::from_secs(2));
                let mut stopped = false;
                let mut last_ping_sent = Instant::now();

                loop {
                    tokio::select! {
                        _ = &mut stop_rx => {
                            stopped = true;
                            break;
                        }
                        _ = ping_interval.tick() => {
                            last_ping_sent = Instant::now();
                            let ts = now_ms();
                            if write_frame(&mut writer, &ClientMessage::Ping(ts)).await.is_err() {
                                break;
                            }
                        }
                        Some(msg) = outgoing_rx.recv() => {
                            if write_frame(&mut writer, &msg).await.is_err() {
                                break;
                            }
                        }
                        incoming = read_frame::<_, ServerMessage>(&mut reader) => {
                            match incoming {
                                Ok(ServerMessage::StateSnapshot(snap)) => {
                                    shared_c.lock().unwrap().latest_state = Some(snap);
                                }
                                Ok(ServerMessage::PreviewFrame { width, height, jpeg_bytes, .. }) => {
                                    let mut g = shared_c.lock().unwrap();
                                    g.preview_seq += 1;
                                    let seq = g.preview_seq;
                                    g.latest_preview = Some(PreviewPacket {
                                        width,
                                        height,
                                        jpeg_bytes,
                                        seq,
                                    });
                                }
                                Ok(msg @ ServerMessage::ScreenshotData { .. }) => {
                                    let mut g = shared_c.lock().unwrap();
                                    if g.incoming_events.len() >= 16 {
                                        g.incoming_events.pop_front();
                                    }
                                    g.incoming_events.push_back(msg);
                                }
                                Ok(ServerMessage::Pong(_)) => {
                                    let rtt = last_ping_sent.elapsed().as_secs_f32() * 1000.0;
                                    shared_c.lock().unwrap().rtt_ms = rtt;
                                }
                                Ok(ServerMessage::AuthResult { .. }) => {}
                                Err(_) => break,
                            }
                        }
                    }
                }

                if stopped {
                    break;
                }
                shared_c.lock().unwrap().status = Some(ConnectionStatus::Disconnected);
                tokio::select! {
                    _ = &mut stop_rx => break,
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
            }
        });

        Ok(Self {
            outgoing_tx,
            shared,
            stop_tx,
            _runtime: runtime,
        })
    }

    pub fn send(&self, msg: ClientMessage) {
        let _ = self.outgoing_tx.try_send(msg);
    }

    pub fn status(&self) -> ConnectionStatus {
        self.shared
            .lock()
            .unwrap()
            .status
            .clone()
            .unwrap_or(ConnectionStatus::Disconnected)
    }

    pub fn rtt_ms(&self) -> f32 {
        self.shared.lock().unwrap().rtt_ms
    }

    pub fn latest_state(&self) -> Option<NodeStateSnapshot> {
        self.shared.lock().unwrap().latest_state.clone()
    }

    pub fn take_preview_if_newer(&self, last_seq: u64) -> Option<PreviewPacket> {
        let g = self.shared.lock().unwrap();
        let pkt = g.latest_preview.as_ref()?;
        if pkt.seq > last_seq {
            Some(pkt.clone())
        } else {
            None
        }
    }

    pub fn try_recv_event(&self) -> Option<ServerMessage> {
        self.shared.lock().unwrap().incoming_events.pop_front()
    }

    pub fn disconnect(self) {
        let _ = self.stop_tx.send(());
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
