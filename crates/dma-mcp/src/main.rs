// Implements 3:1:1a, 2:1:2b.
use dma_mcp::{HttpMcpBackend, handle_json_rpc};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Room for a 10 MB image sent inline as base64 (13:3:1c) plus the JSON-RPC envelope.
const MAX_MESSAGE_BYTES: usize = dma_mcp::MAX_MCP_BODY_BYTES;

async fn read_message<R: AsyncBufRead + Unpin>(reader: &mut R) -> std::io::Result<Option<Vec<u8>>> {
    let mut message = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok((!message.is_empty()).then_some(message));
        }
        let end = available.iter().position(|b| *b == b'\n').map(|i| i + 1);
        let count = end.unwrap_or(available.len());
        if message.len() + count > MAX_MESSAGE_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "MCP message exceeds 16 MiB",
            ));
        }
        message.extend_from_slice(&available[..count]);
        reader.consume(count);
        if end.is_some() {
            return Ok(Some(message));
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let url = std::env::var("DMA_SERVER_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".into());
    let backend = HttpMcpBackend::new(&url, std::env::var("DMA_AGENT_API_KEY").ok())
        .map_err(|e| anyhow::anyhow!(e.message))?;
    let mut input = BufReader::new(tokio::io::stdin());
    let mut output = tokio::io::stdout();
    while let Some(message) = read_message(&mut input).await? {
        if let Some(response) = handle_json_rpc(&backend, None, &message).await {
            output.write_all(response.to_string().as_bytes()).await?;
            output.write_all(b"\n").await?;
            output.flush().await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn stdio_messages_are_bounded_and_eof_preserves_last_message() {
        let mut reader = BufReader::new(&b"one\ntwo"[..]);
        assert_eq!(read_message(&mut reader).await.unwrap().unwrap(), b"one\n");
        assert_eq!(read_message(&mut reader).await.unwrap().unwrap(), b"two");
        assert!(read_message(&mut reader).await.unwrap().is_none());
        let oversized = vec![b'x'; MAX_MESSAGE_BYTES + 1];
        let mut reader = BufReader::new(oversized.as_slice());
        assert_eq!(
            read_message(&mut reader).await.unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
    }
}
