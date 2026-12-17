//! A gaw-style command socket so a schematic editor (xschem) can send nets to plot.
//! Opt-in, and bound to 127.0.0.1 only. Each line received is one command; each
//! gets exactly one reply line, which is what xschem's `gaw_cmd` waits for.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// The longest command line read; a longer one closes the connection.
const MAX_LINE: u64 = 64 * 1024;

/// A command line and where its one-line reply goes.
pub type Request = (String, Sender<String>);

pub fn start(port: u16, repaint: impl Fn() + Send + Clone + 'static) -> std::io::Result<Receiver<Request>> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (tx, repaint) = (tx.clone(), repaint.clone());
            std::thread::spawn(move || {
                let Ok(mut out) = stream.try_clone() else { return };
                let mut input = BufReader::new(stream);
                let mut first = true;
                loop {
                    let mut buf = Vec::new();
                    // A line is capped, so a peer that never sends a newline can't grow memory.
                    match (&mut input).take(MAX_LINE).read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(_) if !buf.ends_with(b"\n") && buf.len() as u64 == MAX_LINE => return,
                        Ok(_) => {}
                    }
                    let Ok(line) = String::from_utf8(buf) else { return };
                    let line = line.trim().to_string();
                    if line.is_empty() {
                        continue;
                    }
                    // A web page can post to 127.0.0.1 too: a connection that does not open
                    // with a known command (an HTTP request line, say) is dropped unread.
                    if std::mem::take(&mut first) && matches!(parse(&line), Cmd::Unknown(_)) {
                        return;
                    }
                    let (rtx, rrx) = channel();
                    if tx.send((line, rtx)).is_err() {
                        return; // the viewer closed
                    }
                    repaint();
                    let reply = rrx.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_| "error: no answer".into());
                    if writeln!(out, "{reply}").is_err() {
                        return;
                    }
                }
            });
        }
    });
    Ok(rx)
}

/// A command, split into its word and the rest.
pub enum Cmd<'a> {
    /// `table_set file.raw`: the file the next nets come from (opened if needed).
    TableSet(&'a str),
    /// `copyvar v(net) sel #color` (gaw), or `plot expr` (ngmog): plot it.
    Plot(&'a str),
    /// `open file.raw`
    Open(&'a str),
    Unknown(&'a str),
}

pub fn parse(line: &str) -> Cmd<'_> {
    let (word, rest) = line.split_once(char::is_whitespace).map_or((line, ""), |(w, r)| (w, r.trim()));
    match word.to_ascii_lowercase().as_str() {
        "table_set" => Cmd::TableSet(rest),
        // gaw's copyvar has trailing "sel <color>" arguments; the name is the first word.
        "copyvar" => Cmd::Plot(rest.split_whitespace().next().unwrap_or("")),
        "plot" => Cmd::Plot(rest),
        "open" => Cmd::Open(rest),
        _ => Cmd::Unknown(word),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        assert!(matches!(parse("table_set rc.raw"), Cmd::TableSet("rc.raw")));
        assert!(matches!(parse("copyvar v(out) sel #ff0000"), Cmd::Plot("v(out)")));
        assert!(matches!(parse("plot db20(v(out) / v(in))"), Cmd::Plot("db20(v(out) / v(in))")));
        assert!(matches!(parse("bogus 1"), Cmd::Unknown("bogus")));
    }

    #[test]
    fn one_reply_per_line() {
        let port = 20211;
        let rx = start(port, || {}).unwrap();
        std::thread::spawn(move || {
            for (line, reply) in rx {
                let _ = reply.send(format!("ok {line}"));
            }
        });
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(b"table_set a.raw\ncopyvar v(x) sel #00ff00\n").unwrap();
        let mut r = BufReader::new(s);
        let (mut a, mut b) = (String::new(), String::new());
        r.read_line(&mut a).unwrap();
        r.read_line(&mut b).unwrap();
        assert_eq!((a.trim(), b.trim()), ("ok table_set a.raw", "ok copyvar v(x) sel #00ff00"));
    }

    #[test]
    fn http_is_dropped() {
        let port = 20212;
        let rx = start(port, || {}).unwrap();
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(b"POST / HTTP/1.1\r\nHost: x\r\n\r\nplot v(x)\n").unwrap();
        let mut reply = String::new();
        assert_eq!(BufReader::new(s).read_line(&mut reply).unwrap(), 0, "closed without a reply");
        assert!(rx.try_recv().is_err());
    }
}
