//! Throwaway spike that receives a phone's motion stream over UDP, logs it and measures the link.
//!
//! `phone-link receive` shows a pairing code, accepts one phone that sends it, pings the phone to
//! estimate the clock offset, and after the run prints rate, latency, jitter and loss.

use std::{
    env,
    io::ErrorKind,
    net::{SocketAddr, UdpSocket},
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use phone_link::{
    link::{Link, to_csv},
    pairing::{format_code, parse_code, random_code, random_session},
    wire::Packet,
};

const USAGE: &str = "usage: phone-link receive [options]
  --port <n>       UDP port to listen on (default 47620)
  --seconds <n>    how long to stream after pairing (default 60)
  --code <dddddd>  pairing code to accept (default: a random one)
  --out <file>     write the samples as CSV
  --wait <n>       seconds to wait for a phone to pair (default 300)";

const DEFAULT_PORT: u16 = 47_620;
const POLL: Duration = Duration::from_millis(10);
const PING_EVERY: Duration = Duration::from_millis(200);
const RECEIVE_BUFFER: usize = 2048;

#[derive(Debug, PartialEq)]
struct Options {
    port: u16,
    seconds: u64,
    wait: u64,
    code: Option<u32>,
    out: Option<PathBuf>,
}

fn parse_options(args: &[String]) -> Result<Options> {
    let mut options = Options {
        port: DEFAULT_PORT,
        seconds: 60,
        wait: 300,
        code: None,
        out: None,
    };
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .with_context(|| format!("{flag} needs a value\n{USAGE}"))?;
        match flag.as_str() {
            "--port" => options.port = value.parse().context("--port is not a port number")?,
            "--seconds" => options.seconds = value.parse().context("--seconds is not a number")?,
            "--wait" => options.wait = value.parse().context("--wait is not a number")?,
            "--code" => {
                options.code = Some(parse_code(value).context("--code is not six digits")?);
            }
            "--out" => options.out = Some(PathBuf::from(value)),
            other => bail!("unknown option {other}\n{USAGE}"),
        }
    }
    Ok(options)
}

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.split_first() {
        Some((command, rest)) if command == "receive" => receive(&parse_options(rest)?),
        _ => bail!(USAGE),
    }
}

fn now_ns(clock: &Instant) -> u64 {
    u64::try_from(clock.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

/// The address of the interface the OS would use for outgoing traffic. It sends nothing: a UDP
/// "connect" only asks the routing table.
fn address_hint(port: u16) -> String {
    let probe = UdpSocket::bind("0.0.0.0:0").and_then(|socket| {
        socket.connect("192.0.2.1:9")?;
        socket.local_addr()
    });
    match probe {
        Ok(address) => format!("{}:{port}", address.ip()),
        Err(_) => format!("<this PC's IP, see ipconfig>:{port}"),
    }
}

fn send(socket: &UdpSocket, to: SocketAddr, packet: &Packet) -> Result<()> {
    let bytes = packet.encode().context("encoding a packet")?;
    socket
        .send_to(&bytes, to)
        .with_context(|| format!("sending to {to}"))?;
    Ok(())
}

fn receive(options: &Options) -> Result<()> {
    let socket = UdpSocket::bind(("0.0.0.0", options.port))
        .with_context(|| format!("binding UDP port {}", options.port))?;
    socket
        .set_read_timeout(Some(POLL))
        .context("setting the read timeout")?;
    let code = options.code.unwrap_or_else(random_code);
    let mut link = Link::new(code, random_session());
    let clock = Instant::now();

    println!("Pairing code: {}", format_code(code));
    println!(
        "Enter this address on the phone: {}",
        address_hint(options.port)
    );
    println!("Waiting up to {} s for a phone ...", options.wait);

    let (mut buffer, mut malformed) = ([0_u8; RECEIVE_BUFFER], 0_u64);
    let mut paired_at: Option<Instant> = None;
    let mut next_ping = Instant::now();
    loop {
        match link.phone() {
            None if clock.elapsed() > Duration::from_secs(options.wait) => {
                bail!("no phone paired within {} s", options.wait)
            }
            Some(_) if paired_at.is_none() => {
                paired_at = Some(Instant::now());
                println!(
                    "Paired with \"{}\". Streaming for {} s ...",
                    link.phone_name(),
                    options.seconds
                );
            }
            _ => {}
        }
        if link.finished() || paired_at.is_some_and(|at| at.elapsed().as_secs() >= options.seconds)
        {
            break;
        }
        if let Some(phone) = link.phone()
            && Instant::now() >= next_ping
        {
            send(&socket, phone, &link.next_ping(now_ns(&clock)))?;
            // Never catch up on missed slots: a burst of pings after a long pairing wait would
            // queue behind each other and inflate the round trips.
            next_ping = Instant::now() + PING_EVERY;
        }
        match socket.recv_from(&mut buffer) {
            Ok((len, from)) => {
                let rx_ns = now_ns(&clock);
                match Packet::decode(&buffer[..len]) {
                    Ok(packet) => {
                        if let Some(reply) = link.handle(from, &packet, rx_ns) {
                            send(&socket, from, &reply)?;
                        }
                    }
                    Err(_) => malformed += 1,
                }
            }
            // Windows reports an ICMP "port unreachable" from an earlier send as a reset.
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::ConnectionReset
                ) => {}
            Err(error) => return Err(error).context("receiving a datagram"),
        }
    }

    if let Some(phone) = link.phone() {
        send(&socket, phone, &link.bye())?;
    }
    println!("\n{}malformed datagrams: {malformed}", link.report());
    if let Some(path) = &options.out {
        std::fs::write(path, to_csv(link.samples()))
            .with_context(|| format!("writing {}", path.display()))?;
        println!(
            "wrote {} samples to {}",
            link.samples().len(),
            path.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn test_parse_options_no_arguments_returns_defaults() {
        let options = parse_options(&[]).expect("defaults parse");
        assert_eq!(
            options,
            Options {
                port: 47_620,
                seconds: 60,
                wait: 300,
                code: None,
                out: None
            }
        );
    }

    #[test]
    fn test_parse_options_all_flags_are_read() {
        let options = parse_options(&args(&[
            "--port",
            "5000",
            "--seconds",
            "5",
            "--wait",
            "30",
            "--code",
            "000123",
            "--out",
            "a.csv",
        ]))
        .expect("flags parse");
        assert_eq!(options.port, 5000);
        assert_eq!((options.seconds, options.wait), (5, 30));
        assert_eq!(options.code, Some(123));
        assert_eq!(options.out, Some(PathBuf::from("a.csv")));
    }

    #[test]
    fn test_parse_options_bad_input_returns_errors() {
        assert!(parse_options(&args(&["--port"])).is_err());
        assert!(parse_options(&args(&["--port", "x"])).is_err());
        assert!(parse_options(&args(&["--code", "12345"])).is_err());
        assert!(parse_options(&args(&["--nope", "1"])).is_err());
    }
}
