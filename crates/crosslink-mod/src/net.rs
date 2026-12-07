//! The network side: one thread with its own tokio runtime per connection. The game thread
//! talks to it through channels only, since `Obj` handles must stay on the game thread.

use anyhow::Result;
use crosslink_client::{Client, ConnectLink};
use crosslink_protocol::*;
use std::sync::mpsc;
use tokio::sync::mpsc as tmpsc;

pub enum Event {
    Connected(Welcome),
    /// The connection ended; the text is for the user.
    Closed(String),
    Stream(StreamMsg),
    Datagram(Datagram),
}

pub enum Cmd {
    Stream(StreamMsg),
    Datagram(Datagram),
}

/// Dropping it closes the connection.
pub struct Net {
    cmd: tmpsc::UnboundedSender<Cmd>,
    pub events: mpsc::Receiver<Event>,
}

impl Net {
    pub fn connect(link: ConnectLink, hello: Hello) -> Net {
        let (cmd, cmd_rx) = tmpsc::unbounded_channel();
        let (ev, events) = mpsc::channel();
        std::thread::Builder::new()
            .name("crosslink-net".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                let reason = match rt
                    .map_err(anyhow::Error::from)
                    .and_then(|rt| rt.block_on(run(link, hello, cmd_rx, ev.clone())))
                {
                    Ok(()) => "disconnected".to_string(),
                    Err(e) => format!("{e:#}"),
                };
                let _ = ev.send(Event::Closed(reason));
            })
            .expect("spawn network thread");
        Net { cmd, events }
    }

    pub fn send(&self, msg: StreamMsg) {
        let _ = self.cmd.send(Cmd::Stream(msg));
    }

    pub fn datagram(&self, msg: Datagram) {
        let _ = self.cmd.send(Cmd::Datagram(msg));
    }
}

async fn run(
    link: ConnectLink,
    hello: Hello,
    mut cmd: tmpsc::UnboundedReceiver<Cmd>,
    ev: mpsc::Sender<Event>,
) -> Result<()> {
    let mut client = Client::connect(&link, hello).await?;
    let _ = ev.send(Event::Connected(client.welcome.clone()));
    let conn = client.conn.clone();
    loop {
        tokio::select! {
            c = cmd.recv() => match c {
                Some(Cmd::Stream(m)) => client.send(&m).await?,
                Some(Cmd::Datagram(d)) => client.send_datagram(&d)?,
                None => {
                    conn.close(0u32.into(), b"bye");
                    // ponytail: give the endpoint a moment to send the close frame before the
                    // runtime goes away; otherwise the server only notices at its idle timeout.
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    return Ok(());
                }
            },
            m = client.recv() => { let _ = ev.send(Event::Stream(m?)); }
            d = conn.read_datagram() => {
                if let Ok(d) = decode_datagram(&d?) {
                    let _ = ev.send(Event::Datagram(d));
                }
            }
        }
    }
}
