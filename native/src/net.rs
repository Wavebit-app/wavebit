//! Whether wavebit can reach the internet, decided from real probes rather
//! than the system's online and offline events (a café's sign-in page says
//! "online", a dead VPN says nothing). DESIGN.md › Offline banner.
//!
//! Nothing is sent while online. A hint of trouble (the system going offline,
//! a stream stalling, waking from sleep, Try again) starts a round: a DNS
//! lookup, a TCP connection to port 443 and an HTTPS `generate_204`, each
//! with its own timeout. A verdict needs two rounds that agree; while offline
//! the rounds back off from 2 to 30 seconds.

use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use napi::threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode};
use napi::{Error, Result, Status, Unknown};
use napi_derive::napi;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Net {
    Online,
    /// A round is under way after a hint of trouble.
    Checking,
    Offline,
    /// Something answers, but not the internet: a network sign-in page.
    Limited,
}

impl Net {
    pub fn name(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Checking => "checking",
            Self::Offline => "offline",
            Self::Limited => "limited",
        }
    }
}

/// What one round of probes found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// HTTPS `generate_204` answered 204 with no body.
    Reachable,
    /// The network answered, but with something else: a sign-in page.
    Portal,
    /// No name lookup, no connection, or no answer.
    Down,
}

/// While offline: 2, 4, 8, 15, then every 30 seconds (each ±20 %).
const BACKOFF_MS: [u64; 5] = [2_000, 4_000, 8_000, 15_000, 30_000];
/// Between the two rounds that must agree.
const CONFIRM_MS: u64 = 1_000;
/// Rounds that must agree before the state changes.
const AGREE: u32 = 2;

/// The connection's state and when to check next. Pure, so it can be tested
/// with fake verdicts and a fake clock.
#[derive(Debug)]
pub struct Machine {
    pub state: Net,
    /// Where it was before checking began.
    from: Net,
    /// When the state last changed, in ms since the Unix epoch.
    pub since_ms: i64,
    downs: u32,
    portals: u32,
    passes: u32,
    backoff: usize,
    /// The next round is due in this many ms; None plans no round.
    pub next_in: Option<u64>,
    /// The last change was coming back from offline or a sign-in page.
    pub back: bool,
}

impl Machine {
    pub fn new(now_ms: i64) -> Self {
        Self {
            state: Net::Online,
            from: Net::Online,
            since_ms: now_ms,
            downs: 0,
            portals: 0,
            passes: 0,
            backoff: 0,
            next_in: None,
            back: false,
        }
    }

    fn set(&mut self, state: Net, now_ms: i64) -> bool {
        if state == self.state {
            return false;
        }
        self.state = state;
        self.since_ms = now_ms;
        true
    }

    /// A reason to check now: trouble while online, or the system, a wake or
    /// Try again while offline. True when the state changed.
    pub fn hint(&mut self, now_ms: i64) -> bool {
        self.next_in = Some(0);
        self.back = false;
        if self.state == Net::Online {
            self.from = Net::Online;
            self.downs = 0;
            self.portals = 0;
            self.passes = 0;
            return self.set(Net::Checking, now_ms);
        }
        false
    }

    fn back_off(&mut self, jitter: f64) {
        let base = BACKOFF_MS[self.backoff.min(BACKOFF_MS.len() - 1)] as f64;
        self.backoff += 1;
        self.next_in = Some((base * (0.8 + 0.4 * jitter.clamp(0.0, 1.0))) as u64);
    }

    /// One round's verdict; `jitter` is a uniform draw in 0..1. True when the
    /// state changed.
    pub fn round(&mut self, verdict: Verdict, now_ms: i64, jitter: f64) -> bool {
        self.back = false;
        match verdict {
            Verdict::Reachable => {
                self.downs = 0;
                self.portals = 0;
                self.passes += 1;
                // A false alarm while online needs one good round; coming
                // back from offline needs two.
                let needed = if self.from == Net::Online && self.state == Net::Checking {
                    1
                } else {
                    AGREE
                };
                if self.passes < needed {
                    self.next_in = Some(CONFIRM_MS);
                    return false;
                }
                let coming_back = matches!(self.state, Net::Offline | Net::Limited)
                    || (self.state == Net::Checking && self.from != Net::Online);
                self.passes = 0;
                self.backoff = 0;
                self.next_in = None;
                self.from = Net::Online;
                let changed = self.set(Net::Online, now_ms);
                self.back = changed && coming_back;
                changed
            }
            Verdict::Down | Verdict::Portal => {
                self.passes = 0;
                let (count, target) = if verdict == Verdict::Down {
                    self.downs += 1;
                    self.portals = 0;
                    (self.downs, Net::Offline)
                } else {
                    self.portals += 1;
                    self.downs = 0;
                    (self.portals, Net::Limited)
                };
                if count < AGREE {
                    self.next_in = Some(CONFIRM_MS);
                    return false;
                }
                let changed = self.set(target, now_ms);
                if changed {
                    self.from = target;
                }
                self.back_off(jitter);
                changed
            }
        }
    }
}

/// Where a round looks. YouTube, which wavebit already talks to.
#[derive(Clone, Debug)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub url: String,
}

impl Default for Target {
    fn default() -> Self {
        Self {
            host: "music.youtube.com".into(),
            port: 443,
            url: "https://www.youtube.com/generate_204".into(),
        }
    }
}

const DNS_TIMEOUT: Duration = Duration::from_secs(2);
const TCP_TIMEOUT: Duration = Duration::from_secs(2);
const HTTP_TIMEOUT: Duration = Duration::from_secs(3);

/// What the HTTPS probe saw.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    NoContent,
    /// A response, or a TLS handshake, that isn't YouTube's 204.
    Other,
    Nothing,
}

fn ask(url: &str) -> Answer {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(HTTP_TIMEOUT))
        .http_status_as_error(false)
        // A sign-in page redirects; following it would hide that.
        .max_redirects(0)
        .proxy(ureq::Proxy::try_from_env())
        .user_agent("wavebit")
        .build()
        .into();
    match agent.get(url).call() {
        Ok(mut response) => {
            let empty = response
                .body_mut()
                .with_config()
                .limit(1024)
                .read_to_vec()
                .map(|b| b.is_empty())
                .unwrap_or(false);
            if response.status().as_u16() == 204 && empty {
                Answer::NoContent
            } else {
                Answer::Other
            }
        }
        // A portal intercepting TLS shows up as a certificate the probe refuses.
        Err(ureq::Error::Rustls(_) | ureq::Error::Tls(_) | ureq::Error::Protocol(_)) => {
            Answer::Other
        }
        Err(_) => Answer::Nothing,
    }
}

/// Runs `job` on its own thread and waits at most `timeout` for it.
fn within<T: Send + 'static>(
    timeout: Duration,
    job: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(job());
    });
    rx.recv_timeout(timeout).ok()
}

/// One round: DNS then TCP on one thread, HTTPS on another, in parallel.
pub fn probe(target: &Target) -> Verdict {
    let url = target.url.clone();
    let https = thread::spawn(move || ask(&url));
    let (host, port) = (target.host.clone(), target.port);
    let addrs = within(DNS_TIMEOUT, move || {
        (host.as_str(), port)
            .to_socket_addrs()
            .map(|a| a.collect::<Vec<_>>())
            .unwrap_or_default()
    })
    .unwrap_or_default();
    let tcp = addrs
        .iter()
        .take(3)
        .any(|addr| TcpStream::connect_timeout(addr, TCP_TIMEOUT).is_ok());
    let answer = https.join().unwrap_or(Answer::Nothing);
    verdict(!addrs.is_empty(), tcp, &answer)
}

fn verdict(dns: bool, tcp: bool, answer: &Answer) -> Verdict {
    match answer {
        Answer::NoContent => Verdict::Reachable,
        _ if !dns || !tcp => Verdict::Down,
        Answer::Other => Verdict::Portal,
        Answer::Nothing => Verdict::Down,
    }
}

// --- The checker the app runs --------------------------------------------------

#[napi(object)]
pub struct NetState {
    /// online, checking, offline or limited.
    pub state: String,
    /// When it last changed, in ms since the Unix epoch.
    pub since: f64,
    /// It just came back from offline or a sign-in page.
    pub back: bool,
}

struct Shared {
    machine: Machine,
    stopped: bool,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn state_of(m: &Machine) -> NetState {
    NetState {
        state: m.state.name().into(),
        since: m.since_ms as f64,
        back: m.back,
    }
}

#[napi]
pub struct Connectivity {
    shared: Arc<(Mutex<Shared>, Condvar)>,
}

#[napi]
impl Connectivity {
    /// `on_change` gets the state as JSON each time it changes.
    #[napi(constructor)]
    pub fn new(
        on_change: ThreadsafeFunction<String, Unknown<'static>, String, Status, false>,
    ) -> Result<Self> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let shared = Arc::new((
            Mutex::new(Shared {
                machine: Machine::new(now_ms()),
                stopped: false,
            }),
            Condvar::new(),
        ));
        let worker = shared.clone();
        let emit = move |s: NetState| {
            let json = format!(
                r#"{{"state":"{}","since":{},"back":{}}}"#,
                s.state, s.since, s.back
            );
            on_change.call(json, ThreadsafeFunctionCallMode::NonBlocking);
        };
        thread::Builder::new()
            .name("wavebit-net".into())
            .spawn(move || run(&worker, &Target::default(), emit))
            .map_err(|e| Error::new(Status::GenericFailure, format!("net: {e}")))?;
        Ok(Self { shared })
    }

    /// Check now: a stream stalled, the system says offline or online, the
    /// computer woke, or the listener pressed Try again.
    #[napi]
    pub fn check(&self) {
        let (lock, wake) = &*self.shared;
        if let Ok(mut s) = lock.lock() {
            s.machine.hint(now_ms());
            wake.notify_all();
        }
    }

    #[napi]
    pub fn state(&self) -> NetState {
        let (lock, _) = &*self.shared;
        lock.lock()
            .map(|s| state_of(&s.machine))
            .unwrap_or(NetState {
                state: "online".into(),
                since: 0.0,
                back: false,
            })
    }

    #[napi]
    pub fn stop(&self) {
        let (lock, wake) = &*self.shared;
        if let Ok(mut s) = lock.lock() {
            s.stopped = true;
            wake.notify_all();
        }
    }
}

fn run(shared: &Arc<(Mutex<Shared>, Condvar)>, target: &Target, emit: impl Fn(NetState)) {
    let (lock, wake) = &**shared;
    let mut seed = now_ms() as u64 | 1;
    let mut jitter = move || {
        // xorshift: a little spread so many computers don't retry in step.
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut told = Net::Online;
    loop {
        // Wait until a round is due (or forever while online).
        {
            let Ok(mut s) = lock.lock() else { return };
            if s.machine.state != told {
                told = s.machine.state;
                emit(state_of(&s.machine));
            }
            loop {
                if s.stopped {
                    return;
                }
                match s.machine.next_in {
                    Some(0) => break,
                    Some(ms) => {
                        let Ok((next, timeout)) = wake.wait_timeout(s, Duration::from_millis(ms))
                        else {
                            return;
                        };
                        s = next;
                        if timeout.timed_out() {
                            break;
                        }
                    }
                    None => {
                        let Ok(next) = wake.wait(s) else { return };
                        s = next;
                    }
                }
                if s.machine.state != told {
                    told = s.machine.state;
                    emit(state_of(&s.machine));
                }
            }
            s.machine.next_in = None;
        }
        let verdict = probe(target);
        let Ok(mut s) = lock.lock() else { return };
        // Told after every round, changed or not: a waiting "check now" gets its answer.
        s.machine.round(verdict, now_ms(), jitter());
        told = s.machine.state;
        emit(state_of(&s.machine));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const T: i64 = 1_800_000_000_000;

    #[test]
    fn online_never_checks_by_itself() {
        let m = Machine::new(T);
        assert_eq!(m.state, Net::Online);
        assert_eq!(m.next_in, None);
    }

    #[test]
    fn one_failure_is_not_offline_two_are() {
        let mut m = Machine::new(T);
        assert!(m.hint(T));
        assert_eq!(m.state, Net::Checking);
        assert!(!m.round(Verdict::Down, T + 3_000, 0.5));
        assert_eq!(m.state, Net::Checking);
        assert_eq!(m.next_in, Some(CONFIRM_MS));
        assert!(m.round(Verdict::Down, T + 7_000, 0.5));
        assert_eq!(m.state, Net::Offline);
        assert_eq!(m.since_ms, T + 7_000);
    }

    #[test]
    fn a_false_alarm_clears_on_one_good_round() {
        let mut m = Machine::new(T);
        m.hint(T);
        m.round(Verdict::Down, T + 1, 0.5);
        assert!(m.round(Verdict::Reachable, T + 2, 0.5));
        assert_eq!(m.state, Net::Online);
        assert!(!m.back, "it was never offline");
        assert_eq!(m.next_in, None);
    }

    #[test]
    fn coming_back_needs_two_good_rounds() {
        let mut m = Machine::new(T);
        m.hint(T);
        m.round(Verdict::Down, T, 0.5);
        m.round(Verdict::Down, T, 0.5);
        assert!(!m.round(Verdict::Reachable, T + 10, 0.5));
        assert_eq!(m.state, Net::Offline);
        assert!(m.round(Verdict::Reachable, T + 20, 0.5));
        assert_eq!(m.state, Net::Online);
        assert!(m.back);
    }

    #[test]
    fn backoff_grows_to_thirty_seconds_and_stops_there() {
        let mut m = Machine::new(T);
        m.hint(T);
        m.round(Verdict::Down, T, 0.5);
        let mut waits = vec![];
        for _ in 0..8 {
            m.round(Verdict::Down, T, 0.5);
            waits.push(m.next_in.unwrap());
        }
        assert_eq!(&waits[..5], &[2_000, 4_000, 8_000, 15_000, 30_000]);
        assert!(waits[5..].iter().all(|w| *w == 30_000));
        // Jitter spreads each wait by ±20 %.
        m.round(Verdict::Down, T, 0.0);
        assert_eq!(m.next_in, Some(24_000));
        m.round(Verdict::Down, T, 1.0);
        assert_eq!(m.next_in, Some(36_000));
    }

    #[test]
    fn a_hint_while_offline_checks_at_once_without_changing_state() {
        let mut m = Machine::new(T);
        m.hint(T);
        m.round(Verdict::Down, T, 0.5);
        m.round(Verdict::Down, T, 0.5);
        assert!(!m.hint(T + 5));
        assert_eq!(m.state, Net::Offline);
        assert_eq!(m.next_in, Some(0));
    }

    #[test]
    fn a_sign_in_page_is_limited_not_online() {
        let mut m = Machine::new(T);
        m.hint(T);
        m.round(Verdict::Portal, T, 0.5);
        assert!(m.round(Verdict::Portal, T, 0.5));
        assert_eq!(m.state, Net::Limited);
        // Signing in brings it back after two good rounds.
        m.round(Verdict::Reachable, T, 0.5);
        assert!(m.round(Verdict::Reachable, T, 0.5));
        assert!(m.back);
    }

    #[test]
    fn verdicts_from_what_each_probe_saw() {
        assert_eq!(verdict(true, true, &Answer::NoContent), Verdict::Reachable);
        assert_eq!(verdict(true, true, &Answer::Other), Verdict::Portal);
        assert_eq!(verdict(true, true, &Answer::Nothing), Verdict::Down);
        assert_eq!(verdict(false, false, &Answer::Other), Verdict::Down);
        assert_eq!(verdict(true, false, &Answer::Nothing), Verdict::Down);
    }

    /// A one-request HTTP server on this computer answering `reply`.
    fn serve(reply: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for stream in listener.incoming().take(4) {
                let Ok(mut s) = stream else { continue };
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(reply.as_bytes());
            }
        });
        port
    }

    fn local(port: u16) -> Target {
        Target {
            host: "127.0.0.1".into(),
            port,
            url: format!("http://127.0.0.1:{port}/generate_204"),
        }
    }

    #[test]
    fn probes_a_real_204() {
        let port =
            serve("HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        assert_eq!(probe(&local(port)), Verdict::Reachable);
    }

    #[test]
    fn probes_a_sign_in_page() {
        let port = serve(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 27\r\nConnection: close\r\n\r\n<html>Please sign in</html>",
        );
        assert_eq!(probe(&local(port)), Verdict::Portal);
        let redirect = serve(
            "HTTP/1.1 302 Found\r\nLocation: http://portal.example/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert_eq!(probe(&local(redirect)), Verdict::Portal);
    }

    #[test]
    fn probes_a_closed_port_as_down() {
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        assert_eq!(probe(&local(port)), Verdict::Down);
    }

    #[test]
    fn probes_a_silent_server_as_down_within_its_timeouts() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // Accepts and never answers.
        thread::spawn(move || {
            let _held: Vec<_> = listener.incoming().take(4).collect();
            thread::sleep(Duration::from_secs(10));
        });
        let started = std::time::Instant::now();
        assert_eq!(probe(&local(port)), Verdict::Down);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn an_unknown_host_is_down() {
        let target = Target {
            host: "no-such-host.invalid".into(),
            port: 443,
            url: "http://no-such-host.invalid/generate_204".into(),
        };
        assert_eq!(probe(&target), Verdict::Down);
    }
}
