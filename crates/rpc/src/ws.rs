use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::protocol::frame::Frame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::{Data, OpCode};

const FRAGMENT_BYTES: usize = 1 << 20;

const MAX_MESSAGE_BYTES: usize = 512 << 20;

pub(crate) fn config() -> WebSocketConfig {
    WebSocketConfig {
        max_message_size: Some(MAX_MESSAGE_BYTES),
        max_frame_size: Some(MAX_MESSAGE_BYTES),
        ..WebSocketConfig::default()
    }
}

pub(crate) async fn pump<S>(
    ws: WebSocketStream<S>,
    mut out: mpsc::Receiver<String>,
    inbound: mpsc::Sender<String>,
) -> Option<String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (mut sink, mut stream) = ws.split();
    loop {
        tokio::select! {
            frame = out.recv() => match frame {
                Some(text) => {
                    if let Err(error) = send_text(&mut sink, text).await {
                        return Some(format!("sending to the socket failed: {error}"));
                    }
                }
                None => {
                    let _ = sink.send(WsMessage::Close(None)).await;
                    return None;
                }
            },
            message = stream.next() => match message {
                Some(Ok(WsMessage::Text(text))) => {
                    if inbound.send(text).await.is_err() {
                        return None;
                    }
                }
                Some(Ok(WsMessage::Close(_))) | None => return None,
                Some(Err(error)) => return Some(format!("reading the socket failed: {error}")),
                Some(Ok(_)) => {}
            },
        }
    }
}

async fn send_text<S>(
    sink: &mut futures::stream::SplitSink<WebSocketStream<S>, WsMessage>,
    text: String,
) -> Result<(), tokio_tungstenite::tungstenite::Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if text.len() <= FRAGMENT_BYTES {
        return sink.send(WsMessage::Text(text)).await;
    }
    let bytes = text.into_bytes();
    let mut chunks = bytes.chunks(FRAGMENT_BYTES).peekable();
    let mut opcode = OpCode::Data(Data::Text);
    while let Some(chunk) = chunks.next() {
        let last = chunks.peek().is_none();
        sink.feed(WsMessage::Frame(Frame::message(
            chunk.to_vec(),
            opcode,
            last,
        )))
        .await?;
        opcode = OpCode::Data(Data::Continue);
    }
    sink.flush().await
}
