//! Delivering messages through SMTP.

use std::time::Duration;

use chrono::Utc;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};

use micro_payments_rs::platform::errors::AppError;

use crate::domain::message::{Message, permanent, transient};

/// Bounds a connection when the caller has no deadline.
const SMTP_TIMEOUT: Duration = Duration::from_secs(15);

/// Delivers messages. In production it's an email provider's API; in
/// development, Mailpit, which catches everything we send.
#[rust_micro::async_trait]
pub trait Sender: Send + Sync {
    async fn send(&self, message: &Message) -> Result<(), AppError>;
}

/// Sends messages through an SMTP server.
#[derive(Clone, Debug)]
pub struct Smtp {
    /// `host:port`
    pub addr: String,
    /// An address, like `no-reply@payments.example`.
    pub from: String,
}

impl Smtp {
    pub fn new(addr: impl Into<String>, from: impl Into<String>) -> Self {
        Self {
            addr: addr.into(),
            from: from.into(),
        }
    }

    async fn send_inner(&self, message: &Message) -> Result<(), AppError> {
        let stream = TcpStream::connect(&self.addr)
            .await
            .map_err(|error| transient(format!("smtp: {error}")))?;
        let (read_half, mut writer) = stream.into_split();
        let mut reader = BufReader::new(read_half);

        let (code, text) = read_reply(&mut reader).await?;
        check(code, text, &[220])?;

        command(&mut reader, &mut writer, "EHLO localhost\r\n", &[250]).await?;
        command(
            &mut reader,
            &mut writer,
            &format!("MAIL FROM:<{}>\r\n", self.from),
            &[250],
        )
        .await?;
        command(
            &mut reader,
            &mut writer,
            &format!("RCPT TO:<{}>\r\n", message.to),
            &[250, 251],
        )
        .await?;
        command(&mut reader, &mut writer, "DATA\r\n", &[354]).await?;

        let data = dot_stuff(&format_email(&self.from, message));
        writer
            .write_all(data.as_bytes())
            .await
            .map_err(|error| transient(format!("smtp: {error}")))?;
        writer
            .write_all(b".\r\n")
            .await
            .map_err(|error| transient(format!("smtp: {error}")))?;
        writer
            .flush()
            .await
            .map_err(|error| transient(format!("smtp: {error}")))?;
        let (code, text) = read_reply(&mut reader).await?;
        check(code, text, &[250])?;

        let _ = command(&mut reader, &mut writer, "QUIT\r\n", &[221]).await;
        Ok(())
    }
}

#[rust_micro::async_trait]
impl Sender for Smtp {
    async fn send(&self, message: &Message) -> Result<(), AppError> {
        match timeout(SMTP_TIMEOUT, self.send_inner(message)).await {
            Ok(result) => result,
            Err(_) => Err(transient("smtp: timed out")),
        }
    }
}

async fn command(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    line: &str,
    expected: &[u16],
) -> Result<(), AppError> {
    writer
        .write_all(line.as_bytes())
        .await
        .map_err(|error| transient(format!("smtp: {error}")))?;
    writer
        .flush()
        .await
        .map_err(|error| transient(format!("smtp: {error}")))?;
    let (code, text) = read_reply(reader).await?;
    check(code, text, expected)
}

async fn read_reply(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
) -> Result<(u16, String), AppError> {
    let mut lines = Vec::new();
    let mut code: u16;
    loop {
        let mut buffer = Vec::new();
        let read = reader
            .read_until(b'\n', &mut buffer)
            .await
            .map_err(|error| transient(format!("smtp: {error}")))?;
        if read == 0 {
            return Err(transient("smtp: connection closed"));
        }
        let line = String::from_utf8_lossy(&buffer);
        let line = line.trim_end_matches(['\r', '\n']);
        if line.len() < 3 {
            return Err(transient(format!("smtp: malformed reply {line:?}")));
        }
        let parsed = line[..3]
            .parse::<u16>()
            .map_err(|_| transient(format!("smtp: malformed reply {line:?}")))?;
        code = parsed;
        lines.push(line[3..].trim_start_matches(['-', ' ']).to_owned());
        if line.as_bytes().get(3) != Some(&b'-') {
            break;
        }
    }
    Ok((code, lines.join("\n")))
}

fn check(code: u16, text: String, expected: &[u16]) -> Result<(), AppError> {
    if expected.contains(&code) {
        Ok(())
    } else {
        let message = format!("smtp: {code} {text}");
        if code >= 500 {
            Err(permanent(message))
        } else {
            Err(transient(message))
        }
    }
}

/// Formats a message as an email. Its Message-ID is the event's ID: a mail
/// system that sees the same ID twice can drop the copy.
pub fn format_email(from: &str, message: &Message) -> String {
    format!(
        "From: Payments <{from}>\r\nTo: {}\r\nSubject: {}\r\nMessage-ID: <{}@payments.example>\r\nDate: {}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{}",
        message.to,
        message.subject,
        message.event_id,
        Utc::now().to_rfc2822(),
        message.body
    )
}

/// Doubles leading dots, and ends every line with CRLF, as SMTP DATA requires.
fn dot_stuff(data: &str) -> String {
    let mut out = String::with_capacity(data.len() + 16);
    for line in data.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.starts_with('.') {
            out.push('.');
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    out
}
