use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use protocol::{read_frame, write_frame, ClientMessage, NodeStateSnapshot, ServerMessage};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, watch};
use tracing::{info, warn};

pub struct ServerHandle {
    pub incoming_rx: mpsc::Receiver<ClientMessage>,
    state_tx: watch::Sender<NodeStateSnapshot>,
    preview_tx: watch::Sender<Option<ServerMessage>>,
    event_tx: broadcast::Sender<ServerMessage>,
    connected_count: Arc<AtomicUsize>,
    _runtime: tokio::runtime::Runtime,
}

impl ServerHandle {
    pub fn start(port: u16, token: String, initial_state: NodeStateSnapshot) -> anyhow::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("studio-net")
            .build()?;

        let (incoming_tx, incoming_rx) = mpsc::channel::<ClientMessage>(128);
        let (state_tx, state_rx) = watch::channel(initial_state);
        let (preview_tx, preview_rx) = watch::channel::<Option<ServerMessage>>(None);
        let (event_tx, _) = broadcast::channel::<ServerMessage>(16);
        let connected_count = Arc::new(AtomicUsize::new(0));
        let count_c = Arc::clone(&connected_count);
        let event_tx_c = event_tx.clone();

        let bind_addr = format!("0.0.0.0:{port}");
        runtime.spawn(async move {
            let listener = match TcpListener::bind(&bind_addr).await {
                Ok(l) => {
                    info!("Operator LAN server listening on {bind_addr}");
                    l
                }
                Err(e) => {
                    warn!("Failed to bind operator server on {bind_addr}: {e}");
                    return;
                }
            };

            loop {
                match listener.accept().await {
                    Ok((stream, addr)) => {
                        let _ = stream.set_nodelay(true);
                        let tok = token.clone();
                        let tx = incoming_tx.clone();
                        let s_rx = state_rx.clone();
                        let p_rx = preview_rx.clone();
                        let e_rx = event_tx_c.subscribe();
                        let cc = Arc::clone(&count_c);
                        tokio::spawn(async move {
                            handle_client(stream, addr, tok, tx, s_rx, p_rx, e_rx, cc).await;
                        });
                    }
                    Err(e) => {
                        warn!("Accept error: {e}");
                    }
                }
            }
        });

        Ok(Self {
            incoming_rx,
            state_tx,
            preview_tx,
            event_tx,
            connected_count,
            _runtime: runtime,
        })
    }

    pub fn publish_state(&self, state: NodeStateSnapshot) {
        let _ = self.state_tx.send(state);
    }

    pub fn publish_preview(&self, width: u32, height: u32, timestamp_ms: u64, jpeg_bytes: Vec<u8>) {
        let _ = self.preview_tx.send(Some(ServerMessage::PreviewFrame {
            width,
            height,
            timestamp_ms,
            jpeg_bytes,
        }));
    }

    pub fn broadcast_event(&self, msg: ServerMessage) {
        let _ = self.event_tx.send(msg);
    }

    pub fn connected_operators(&self) -> usize {
        self.connected_count.load(Ordering::Relaxed)
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_client(
    stream: TcpStream,
    addr: SocketAddr,
    expected_token: String,
    incoming_tx: mpsc::Sender<ClientMessage>,
    mut state_rx: watch::Receiver<NodeStateSnapshot>,
    mut preview_rx: watch::Receiver<Option<ServerMessage>>,
    mut event_rx: broadcast::Receiver<ServerMessage>,
    connected_count: Arc<AtomicUsize>,
) {
    let (mut reader, mut writer) = stream.into_split();

    // First message MUST be Auth
    let auth_msg: ClientMessage = match read_frame(&mut reader).await {
        Ok(m) => m,
        Err(e) => {
            warn!("Client {addr} failed auth read: {e}");
            return;
        }
    };

    let client_name = match auth_msg {
        ClientMessage::Auth { token, client_name } if token == expected_token => client_name,
        _ => {
            let _ = write_frame(
                &mut writer,
                &ServerMessage::AuthResult {
                    ok: false,
                    error: Some("Invalid authentication token".into()),
                },
            )
            .await;
            warn!("Rejected unauthorized operator from {addr}");
            return;
        }
    };

    if write_frame(
        &mut writer,
        &ServerMessage::AuthResult {
            ok: true,
            error: None,
        },
    )
    .await
    .is_err()
    {
        return;
    }

    // Send initial state snapshot
    let initial = state_rx.borrow_and_update().clone();
    if write_frame(&mut writer, &ServerMessage::StateSnapshot(initial))
        .await
        .is_err()
    {
        return;
    }

    connected_count.fetch_add(1, Ordering::Relaxed);
    info!("Operator '{client_name}' connected from {addr}");

    let (pong_tx, mut pong_rx) = mpsc::channel::<u64>(16);

    let writer_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                Ok(()) = state_rx.changed() => {
                    let snapshot = state_rx.borrow_and_update().clone();
                    if write_frame(&mut writer, &ServerMessage::StateSnapshot(snapshot)).await.is_err() {
                        break;
                    }
                }
                Ok(()) = preview_rx.changed() => {
                    let frame = preview_rx.borrow_and_update().clone();
                    if let Some(msg) = frame {
                        if write_frame(&mut writer, &msg).await.is_err() {
                            break;
                        }
                    }
                }
                evt = event_rx.recv() => {
                    match evt {
                        Ok(msg) => {
                            if write_frame(&mut writer, &msg).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                Some(ts) = pong_rx.recv() => {
                    if write_frame(&mut writer, &ServerMessage::Pong(ts)).await.is_err() {
                        break;
                    }
                }
                else => break,
            }
        }
    });

    loop {
        match read_frame::<_, ClientMessage>(&mut reader).await {
            Ok(ClientMessage::Ping(ts)) => {
                let _ = pong_tx.try_send(ts);
            }
            Ok(ClientMessage::Auth { .. }) => {}
            Ok(msg) => {
                if incoming_tx.send(msg).await.is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    writer_task.abort();
    connected_count.fetch_sub(1, Ordering::Relaxed);
    info!("Operator '{client_name}' disconnected from {addr}");
}
