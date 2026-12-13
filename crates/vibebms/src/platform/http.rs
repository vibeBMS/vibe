//! HTTP: natively ureq, on a thread a request; in browsers `fetch`
//! (ehttp), on the event loop. Callbacks run on that thread natively and
//! on the event loop on the web. Nothing here logs a request: its headers
//! can carry credentials.
//!
//! Every answer has a limit ([`BODY_MAX`], or the size its request names):
//! a body is counted as it comes (as decoded: a little gzip can be any
//! size), and the request ends once it is past it. Natively a server has so
//! long to be found, to accept a connection, to begin its answer and
//! between any two reads ([`native`]), after which the request's thread
//! ends; a browser keeps its own times, and a request there ends for its
//! caller when no data has come for the stall time.
//!
//! Natively every request names vibeBMS ([`user_agent`]) unless it names
//! itself; in browsers the browser's own User-Agent goes, which a page
//! cannot change (nothing here tries).
//!
//! Natively a request goes where its [`Reach`] lets it: anywhere for an
//! address the app has or the player gave for it (an IR server, the
//! updater); for what a table or a list of events names, to hosts on the
//! internet only, and no redirect from https to http.

use super::{Duration, Instant};
use bmseeker::hosts::STALL_MS;
use bmseeker::net::{Answer, NetError};
use bmseeker::progress::Progress;
use ehttp::streaming::Part;
use std::ops::ControlFlow;
use std::sync::{Arc, Mutex, MutexGuard};

/// vibeBMS's product in a User-Agent: its name, version and where it is
/// from, `vibeBMS/0.1.0 (+https://github.com/vibeBMS/vibe)`. It comes after
/// the HTTP library's on vibeBMS's own requests ([`user_agent`]) and after
/// bmseeker's on bmseeker's downloads (`net::hosts::context`).
pub const PRODUCT: &str = concat!(
    "vibeBMS/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/vibeBMS/vibe)"
);

/// What vibeBMS's own requests are sent with natively (IR, difficulty
/// tables, the updater, skins, the event mirror's lists): the HTTP
/// library's own name and version as it sends it
/// (`bmseeker::config::HTTP_CLIENT`: ehttp's ureq is bmseeker's), kept,
/// then [`PRODUCT`]. Never a browser's.
#[cfg(not(target_arch = "wasm32"))]
pub fn user_agent() -> &'static str {
    static UA: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| bmseeker::config::native_user_agent(PRODUCT));
    &UA
}

/// `req` with vibeBMS's User-Agent, natively, unless it has one.
fn identified(req: ehttp::Request) -> ehttp::Request {
    #[cfg(not(target_arch = "wasm32"))]
    let req = {
        let mut req = req;
        if req.headers.get("user-agent").is_none() {
            req.headers.insert("User-Agent", user_agent());
        }
        req
    };
    req
}

/// A request: `method` is `GET`, `POST`, `PUT` or `DELETE` (anything else
/// is a GET); a JSON body needs its `Content-Type` among `headers`.
pub fn request(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Vec<u8>,
) -> ehttp::Request {
    let mut req = ehttp::Request::get(url);
    req.method = match method {
        "POST" => ehttp::Method::POST,
        "PUT" => ehttp::Method::PUT,
        "DELETE" => ehttp::Method::DELETE,
        _ => ehttp::Method::GET,
    };
    req.body = body;
    for (k, v) in headers {
        req.headers.insert(k, v);
    }
    req
}

/// Where a request may go natively (a browser keeps to its own rules, and
/// the web build's requests go through the vibeBMS proxy, which keeps to
/// these).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Reach {
    /// Wherever its address and its redirects lead: an address the app has,
    /// or one the player gave to be asked as it is (an IR server, which may
    /// be on this machine).
    #[default]
    Any,
    /// Hosts on the internet only: no host of this machine or its networks
    /// ([`local_host`]: by its name or address as written, or by an address
    /// its name resolves to), at the address asked and wherever a redirect
    /// leads, and no redirect from https to http. `own`: the host and port
    /// of the address the player gave, when that is written as one of this
    /// machine or its networks (their own server): asked all the same, it
    /// and no other.
    Public { own: Option<String> },
}

impl Reach {
    /// What an address the player gave (a table, a list of events) and
    /// what it names are kept to: [`Reach::Public`], its own host asked
    /// when it is written as a local one.
    pub fn given(url: &str) -> Reach {
        #[cfg(not(target_arch = "wasm32"))]
        let own = (url.trim().parse::<ureq::http::Uri>().ok())
            .filter(|u| u.host().is_some_and(local_host))
            .and_then(|u| native::authority(&u));
        #[cfg(target_arch = "wasm32")]
        let own = {
            let _ = url;
            None
        };
        Reach::Public { own }
    }
}

/// Whether the host name `host` (an IPv6 address with or without its
/// brackets) is this machine or one of a network of its own: the name
/// `localhost` (and those under it), an address that is unspecified,
/// loopback, private, link-local, shared (100.64/10), unique-local or
/// reserved, or that stands for one ([`local_address`]), or a number that
/// is no plain IPv4 address (`2130706433`, `0x7f.1`, which a resolver
/// reads as one); no name at all too. (BMSeeker keeps its downloads to the
/// same rule.)
#[cfg(not(target_arch = "wasm32"))]
pub fn local_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    let bare = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
    if let Ok(ip) = bare.unwrap_or(&host).parse() {
        return local_address(ip);
    }
    // (a name's last label has a letter; a number's is an address)
    let last = host.rsplit('.').next().unwrap_or("");
    let hex = last.strip_prefix("0x");
    last.is_empty()
        || last.bytes().all(|b| b.is_ascii_digit())
        || hex.is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Whether `ip` is this machine's or a network of its own's
/// ([`local_host`]): also one reserved for tests between networks
/// (198.18/15) or for later use (240/4), and an IPv6 address that stands
/// for an IPv4 one that is (written as IPv4: mapped `::ffff:…`,
/// compatible `::…`; translated: NAT64 `64:ff9b::…`, 6to4 `2002:…`), or
/// that a network translates as it sees fit (NAT64's local-use
/// `64:ff9b:1::/48`).
#[cfg(not(target_arch = "wasm32"))]
pub fn local_address(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(a) => {
            let [x, y, ..] = a.octets();
            x == 0
                || a.is_loopback()
                || a.is_private()
                || a.is_link_local()
                || x >= 240
                || (x == 100 && y & 0xc0 == 64)
                || (x == 198 && y & 0xfe == 18)
        }
        std::net::IpAddr::V6(a) => match embedded_v4(a) {
            Some(v4) => local_address(std::net::IpAddr::V4(v4)),
            None => {
                let s = a.segments();
                a.is_unspecified()
                    || a.is_loopback()
                    || s[0] & 0xfe00 == 0xfc00
                    || s[0] & 0xffc0 == 0xfe80
                    || s[..3] == [0x64, 0xff9b, 1]
            }
        },
    }
}

/// The IPv4 address an IPv6 one stands for: mapped (`::ffff:a.b.c.d`),
/// compatible (`::a.b.c.d`, not `::` nor `::1`), NAT64's well-known prefix
/// (`64:ff9b::a.b.c.d`) or 6to4's (`2002:aabb:ccdd::…`).
#[cfg(not(target_arch = "wasm32"))]
fn embedded_v4(a: std::net::Ipv6Addr) -> Option<std::net::Ipv4Addr> {
    let s = a.segments();
    let v4 = |hi: u16, lo: u16| std::net::Ipv4Addr::from((u32::from(hi) << 16) | u32::from(lo));
    if let Some(v4) = a.to_ipv4_mapped() {
        return Some(v4);
    }
    if s[..6] == [0; 6] && !a.is_unspecified() && !a.is_loopback() {
        return Some(v4(s[6], s[7]));
    }
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return Some(v4(s[6], s[7]));
    }
    (s[0] == 0x2002).then(|| v4(s[1], s[2]))
}

/// The largest answer kept (bytes, as decoded) unless its request is for
/// a file and names its size ([`stream`]): pages, lists, tables and IR
/// answers are JSON or HTML of a few megabytes at most (a player's every
/// score on an IR: tens).
pub const BODY_MAX: u64 = 64 << 20;

fn too_large(limit: u64) -> NetError {
    match limit >> 20 {
        0 => NetError::Other(format!("the answer is larger than {limit} bytes")),
        _ => bmseeker::net::too_large(limit as usize),
    }
}

/// What an answer is given to as it comes.
trait Taker: Send + 'static {
    /// Its head, then its body's chunks (none empty). An error ends the
    /// request.
    fn take(&mut self, part: Part) -> Result<(), NetError>;
    /// How it ended (once).
    fn done(self, end: Result<(), NetError>);
}

/// Send `req`, kept to `reach`, and give its answer to `taker` as it
/// comes. The request ends, for the taker, when the body is whole, when it
/// is larger than `limit` bytes, when the taker fails, when `progress` is
/// cancelled, or when no data has come for `bmseeker::hosts`' stall time
/// (60 s).
fn receive(
    req: ehttp::Request,
    reach: Reach,
    limit: u64,
    progress: Option<Arc<Progress>>,
    taker: impl Taker,
) {
    // (the taker until it is done, when data last came, the body so far)
    struct St<T: Taker> {
        taker: Option<T>,
        last: Instant,
        got: u64,
    }
    // a request let go of with nothing said (no thread to send it on)
    impl<T: Taker> Drop for St<T> {
        fn drop(&mut self) {
            if let Some(t) = self.taker.take() {
                t.done(Err(NetError::Other("the request was not sent".into())));
            }
        }
    }
    fn lock<T: Taker>(st: &Mutex<St<T>>) -> MutexGuard<'_, St<T>> {
        st.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn finish<T: Taker>(st: &Mutex<St<T>>, end: Result<(), NetError>) {
        let taker = lock(st).taker.take();
        if let Some(t) = taker {
            t.done(end);
        }
    }
    let state = Arc::new(Mutex::new(St {
        taker: Some(taker),
        last: Instant::now(),
        got: 0,
    }));
    // a watch: cancelled, or nothing for a while (natively the connection
    // itself ends a request that stalls: `native`)
    if progress.is_some() || super::IS_WEB {
        let st = state.clone();
        super::thread::every(Duration::from_millis(500), move || {
            let stalled = {
                let g = lock(&st);
                if g.taker.is_none() {
                    return false;
                }
                g.last.elapsed() > Duration::from_millis(STALL_MS)
            };
            let end = if progress.as_ref().is_some_and(|p| p.cancelled()) {
                NetError::Cancelled
            } else if stalled {
                NetError::Stalled(STALL_MS / 1000)
            } else {
                return true;
            };
            finish(&st, Err(end));
            false
        });
    }
    start(identified(req), reach, move |part| {
        let mut g = lock(&state);
        let st = &mut *g;
        let Some(taker) = st.taker.as_mut() else {
            return ControlFlow::Break(());
        };
        let end = match part {
            Err(e) => Err(NetError::Other(e)),
            Ok(Part::Chunk(c)) if c.is_empty() => Ok(()),
            Ok(part) => {
                // (a body that says it is too large is not begun)
                let size = match &part {
                    Part::Response(r) => (r.headers.get("content-length"))
                        .and_then(|l| l.trim().parse().ok())
                        .unwrap_or(0),
                    Part::Chunk(c) => st.got + c.len() as u64,
                };
                let is_body = matches!(part, Part::Chunk(_));
                match size > limit {
                    true => Err(too_large(limit)),
                    false => match taker.take(part) {
                        Ok(()) => {
                            if is_body {
                                st.got = size;
                            }
                            st.last = Instant::now();
                            return ControlFlow::Continue(());
                        }
                        Err(e) => Err(e),
                    },
                }
            }
        };
        drop(g);
        finish(&state, end);
        ControlFlow::Break(())
    });
}

/// Send `req` in the background, natively kept to `reach`, and give
/// `on_part` its answer as it comes, until it says to stop: the head, the
/// body in chunks, then an empty chunk at its end; or why there is no
/// more.
fn start(
    req: ehttp::Request,
    reach: Reach,
    on_part: impl Fn(Result<Part, String>) -> ControlFlow<()> + Send + 'static,
) {
    #[cfg(not(target_arch = "wasm32"))]
    super::thread::spawn("http", move || match reach {
        Reach::Any => native::run(&native::AGENT, &req, &on_part),
        Reach::Public { own } => native::run_public(&req, own.as_deref(), &on_part),
    });
    #[cfg(target_arch = "wasm32")]
    {
        let _ = reach;
        ehttp::streaming::fetch(req, on_part);
    }
}

/// Requests natively: ureq, with the times a server is given.
#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::{local_address, local_host, ControlFlow, Duration, Part, STALL_MS};
    use std::io::Read;
    use std::sync::LazyLock;
    use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
    use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
    use ureq::Agent;

    /// How long a host's address may take to be found, and a server to
    /// accept a connection: one that is gone fails in this time, not the
    /// system's (minutes).
    const CONNECT: Duration = Duration::from_secs(15);

    /// How long a server may take to read a request, and to begin its
    /// answer once asked.
    const ANSWER_STARTS: Duration = Duration::from_secs(30);

    /// The redirects a request follows (ureq's own number, which [`AGENT`]
    /// follows by itself).
    const HOPS: usize = 10;

    /// What asking a host of this machine or its networks comes to, where
    /// a request may not ([`super::Reach::Public`]).
    pub(super) const LOCAL: &str = "not asked: an address of this machine or its own network";

    /// The settings of an agent whose servers have `answer_starts` to take
    /// a request and to begin their answer, and `stall` between two reads
    /// (the handshake's and the body's). Statuses are answers, the
    /// system's certificates are trusted on desktops (corporate proxies,
    /// custom CAs), and each request has a connection of its own.
    fn config(
        answer_starts: Duration,
        stall: Duration,
    ) -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
        let tls = ureq::tls::TlsConfig::builder();
        #[cfg(desktop)]
        let tls = tls.root_certs(ureq::tls::RootCerts::PlatformVerifier);
        Agent::config_builder()
            .http_status_as_error(false)
            .tls_config(tls.build())
            .max_idle_connections(0)
            .timeout_resolve(Some(CONNECT))
            .timeout_connect(Some(CONNECT))
            .timeout_send_request(Some(answer_starts))
            .timeout_send_body(Some(answer_starts))
            .timeout_recv_response(Some(answer_starts))
            .timeout_per_read(Some(stall))
    }

    /// An agent of [`config`]'s, which follows redirects by itself.
    pub(super) fn agent(answer_starts: Duration, stall: Duration) -> Agent {
        config(answer_starts, stall).build().into()
    }

    pub(super) static AGENT: LazyLock<Agent> =
        LazyLock::new(|| agent(ANSWER_STARTS, Duration::from_millis(STALL_MS)));

    /// The agents of [`run_public`]: redirects are answers (it follows
    /// them), and connections go to public addresses only ([`Public`]), but
    /// for the player's own host ([`OWN`]).
    static PUBLIC: LazyLock<Agent> = LazyLock::new(|| {
        let config = config(ANSWER_STARTS, Duration::from_millis(STALL_MS));
        Agent::with_parts(
            config.max_redirects(0).build(),
            DefaultConnector::new(),
            Public(DefaultResolver::default()),
        )
    });
    static OWN: LazyLock<Agent> = LazyLock::new(|| {
        let config = config(ANSWER_STARTS, Duration::from_millis(STALL_MS));
        config.max_redirects(0).build().into()
    });

    /// A name that resolved to an address of this machine or its networks
    /// ([`Public`]).
    #[derive(Debug)]
    struct Local;

    impl std::fmt::Display for Local {
        fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str(LOCAL)
        }
    }

    impl std::error::Error for Local {}

    /// Names resolved as ureq resolves them, but to public addresses only:
    /// a name that gives one of this machine or its networks
    /// ([`local_address`]) is not connected to, whatever it is called and
    /// whenever it is looked up (each connection is to what was resolved
    /// for it). A proxy the request is set to go through is the user's
    /// own, wherever it is (and it resolves the hosts asked through it
    /// itself).
    #[derive(Debug)]
    pub(super) struct Public(pub(super) DefaultResolver);

    impl Resolver for Public {
        fn resolve(
            &self,
            uri: &ureq::http::Uri,
            config: &ureq::config::Config,
            timeout: NextTimeout,
        ) -> Result<ResolvedSocketAddrs, ureq::Error> {
            let addrs = self.0.resolve(uri, config, timeout)?;
            let proxy = config.proxy().is_some_and(|p| {
                Some(p.host()) == uri.host() && uri.port_u16().is_none_or(|port| port == p.port())
            });
            if !proxy && addrs.iter().any(|a| local_address(a.ip())) {
                return Err(ureq::Error::Other(Box::new(Local)));
            }
            Ok(addrs)
        }
    }

    /// `uri`'s host and port (its scheme's when it names none), as
    /// [`super::Reach::Public`]'s `own` holds them.
    pub(super) fn authority(uri: &ureq::http::Uri) -> Option<String> {
        let port = uri.port_u16().or(match uri.scheme_str()? {
            s if s.eq_ignore_ascii_case("https") => Some(443),
            s if s.eq_ignore_ascii_case("http") => Some(80),
            _ => None,
        })?;
        Some(format!("{}:{port}", uri.host()?.to_ascii_lowercase()))
    }

    /// `req` sent to `url` through `agent`, with its headers and its own
    /// time for the whole body (`timeout`; none: the stall time alone ends
    /// it).
    fn send(
        agent: &Agent,
        url: &str,
        req: &ehttp::Request,
    ) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
        fn set<B>(mut b: ureq::RequestBuilder<B>, req: &ehttp::Request) -> ureq::RequestBuilder<B> {
            for (k, v) in &req.headers {
                b = b.header(k, v);
            }
            b.config().timeout_recv_body(req.timeout).build()
        }
        let with_body = |b| match req.body.is_empty() {
            true => set(b, req).send_empty(),
            false => set(b, req).send(&req.body[..]),
        };
        let without = |b| match req.body.is_empty() {
            true => set(b, req).call(),
            false => set(b, req).force_send_body().send(&req.body[..]),
        };
        match req.method {
            ehttp::Method::POST => with_body(agent.post(url)),
            ehttp::Method::PUT => with_body(agent.put(url)),
            ehttp::Method::DELETE => without(agent.delete(url)),
            _ => without(agent.get(url)),
        }
    }

    /// A failure of ureq's as it is said.
    fn said(e: ureq::Error) -> String {
        match e {
            ureq::Error::Other(e) if e.is::<Local>() => LOCAL.into(),
            e => e.to_string(),
        }
    }

    /// Where the answer of `from` with `status` and `location` sends a
    /// request next, if it is a redirect: an http or https address, not
    /// from https to http.
    pub(super) fn redirect(
        from: &str,
        status: u16,
        location: Option<&[u8]>,
    ) -> Option<Result<String, String>> {
        if !matches!(status, 301 | 302 | 303 | 307 | 308) {
            return None;
        }
        let to = std::str::from_utf8(location?).ok().map(str::trim);
        let to = to.and_then(|to| url::Url::parse(from).and_then(|u| u.join(to)).ok());
        let Some(to) = to.filter(|u| ["http", "https"].contains(&u.scheme())) else {
            return Some(Err(
                "a redirect to an address that is not a web page's".into()
            ));
        };
        let https = |u: &str| u.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("https:"));
        if https(from) && to.scheme() != "https" {
            return Some(Err("a redirect from https to http: not followed".into()));
        }
        Some(Ok(to.into()))
    }

    /// `req`'s answer kept to [`super::Reach::Public`] (`own`: the
    /// player's own host and port): each address on its way, its own and
    /// where each redirect leads, asked only when it is on the internet
    /// (or is `own`), its redirects followed here (a GET's; another's
    /// redirect is its answer).
    fn public(
        req: &ehttp::Request,
        own: Option<&str>,
    ) -> Result<ureq::http::Response<ureq::Body>, String> {
        let mut at = req.url.trim().to_string();
        for _ in 0..=HOPS {
            let uri: ureq::http::Uri = at.parse().map_err(|e| format!("{e}"))?;
            let agent = match uri.host() {
                _ if own.is_some() && authority(&uri).as_deref() == own => &OWN,
                Some(host) if !local_host(host) => &PUBLIC,
                _ => return Err(LOCAL.into()),
            };
            let res = send(agent, &at, req).map_err(said)?;
            let location = res.headers().get("location").map(|l| l.as_bytes());
            match redirect(&at, res.status().as_u16(), location) {
                Some(to) if req.method == ehttp::Method::GET => at = to?,
                _ => return Ok(res),
            }
        }
        Err(format!("more than {HOPS} redirects"))
    }

    /// Send `req` (a method [`super::request`] makes) through `agent` on
    /// this thread, its answer given to `on_part` as [`super::start`] says.
    pub(super) fn run(
        agent: &Agent,
        req: &ehttp::Request,
        on_part: &dyn Fn(Result<Part, String>) -> ControlFlow<()>,
    ) {
        give(send(agent, &req.url, req).map_err(said), on_part)
    }

    /// [`run`], kept to [`super::Reach::Public`] ([`public`]).
    pub(super) fn run_public(
        req: &ehttp::Request,
        own: Option<&str>,
        on_part: &dyn Fn(Result<Part, String>) -> ControlFlow<()>,
    ) {
        give(public(req, own), on_part)
    }

    /// `res` given to `on_part` as it comes.
    fn give(
        res: Result<ureq::http::Response<ureq::Body>, String>,
        on_part: &dyn Fn(Result<Part, String>) -> ControlFlow<()>,
    ) {
        let mut res = match res {
            Ok(r) => r,
            Err(e) => {
                let _ = on_part(Err(e));
                return;
            }
        };
        let mut headers = ehttp::Headers::default();
        for (k, v) in res.headers() {
            // (a value that is no text: not one read here)
            if let Ok(v) = v.to_str() {
                headers.insert(k, v);
            }
        }
        headers.sort();
        let head = ehttp::PartialResponse {
            url: ureq::ResponseExt::get_uri(&res).to_string(),
            ok: res.status().is_success(),
            status: res.status().as_u16(),
            status_text: res.status().canonical_reason().unwrap_or("").into(),
            headers,
        };
        if on_part(Ok(Part::Response(head))).is_break() {
            return;
        }
        let mut body = res.body_mut().as_reader();
        let mut buf = vec![0; 16 << 10];
        loop {
            let part = match body.read(&mut buf) {
                Ok(n) => Ok(Part::Chunk(buf[..n].to_vec())),
                Err(e) => Err(format!("the answer did not come whole: {e}")),
            };
            let over = !matches!(&part, Ok(Part::Chunk(c)) if !c.is_empty());
            if on_part(part).is_break() || over {
                return;
            }
        }
    }
}

/// An answer, whatever its status.
#[derive(Debug, Default)]
pub struct Response {
    pub status: u16,
    /// Natively all of them; on the web only those CORS lets a page read
    /// (see [`exchange`]).
    pub headers: ehttp::Headers,
    /// The body, a refusal's own words too.
    pub body: Vec<u8>,
}

/// An answer kept whole, and who it is for.
struct Whole<D>(Response, D);

impl<D: FnOnce(Result<Response, NetError>) + Send + 'static> Taker for Whole<D> {
    fn take(&mut self, part: Part) -> Result<(), NetError> {
        match part {
            Part::Response(r) => {
                self.0.status = r.status;
                self.0.headers = r.headers;
            }
            Part::Chunk(c) => self.0.body.extend_from_slice(&c),
        }
        Ok(())
    }
    fn done(self, end: Result<(), NetError>) {
        (self.1)(end.map(|()| self.0))
    }
}

/// Send `req`, kept to `reach`: its answer, of `limit` bytes at most, or
/// why none came.
pub(super) fn call(
    req: ehttp::Request,
    reach: Reach,
    limit: u64,
    on_done: impl FnOnce(Result<Response, NetError>) + Send + 'static,
) {
    receive(req, reach, limit, None, Whole(Response::default(), on_done))
}

/// Send `req`: the body of its answer, or why there is none (a status as
/// `NetError::Status`, which bmseeker's retries and checks look at).
pub fn fetch(req: ehttp::Request, on_done: impl FnOnce(Answer) + Send + 'static) {
    call(req, Reach::Any, BODY_MAX, move |r| {
        on_done(r.and_then(|r| match r.status {
            200..=299 => Ok(r.body),
            n => Err(NetError::Status(n)),
        }))
    });
}

/// How long [`exchange`] waits for a whole answer: a request left hanging
/// would hold the IR outbox's item in "sending".
const EXCHANGE_LIMIT: Duration = Duration::from_secs(30);

/// Send `req` (IR requests) and give its answer whatever its status, with
/// the headers and the body: `Retry-After` and `ETag`, a refusal's JSON.
/// `Err` means no answer came: the connection failed, the browser refused
/// it, the answer is larger than [`BODY_MAX`], or nothing came within 30 s
/// (`NetError::Stalled`).
///
/// On the web this is the browser's `fetch`, in CORS mode and without
/// cookies:
/// - `Authorization`, or a `Content-Type` other than a form's or plain
///   text (JSON), makes the browser ask the server first (a preflight); a
///   server that does not allow them, or sends no CORS headers at all, is
///   a failed connection here, with no status.
/// - A page reads only the safelisted response headers (`Cache-Control`,
///   `Content-Language`, `Content-Length`, `Content-Type`, `Expires`,
///   `Last-Modified`, `Pragma`) and those the server names in
///   `Access-Control-Expose-Headers`: `Retry-After` and `ETag` are missing
///   unless the server exposes them.
/// - An error answer without the CORS headers reaches the page as a
///   failed connection too, its status and body unread.
/// - The browser's cache revalidates by itself: without an `If-None-Match`
///   of the page's own, a 304 comes here as the 200 it confirmed.
pub fn exchange(
    req: ehttp::Request,
    on_done: impl FnOnce(Result<Response, NetError>) + Send + 'static,
) {
    exchange_within(req, EXCHANGE_LIMIT, on_done)
}

fn exchange_within(
    req: ehttp::Request,
    limit: Duration,
    on_done: impl FnOnce(Result<Response, NetError>) + Send + 'static,
) {
    // the answer or the watchdog, whichever is first
    let done = Arc::new(Mutex::new(Some(on_done)));
    let take = |d: &Mutex<Option<_>>| d.lock().unwrap_or_else(|e| e.into_inner()).take();
    let watch = done.clone();
    super::thread::after(limit, move || {
        if let Some(f) = take(&watch) {
            f(Err(NetError::Stalled(limit.as_secs())));
        }
    });
    call(req, Reach::Any, BODY_MAX, move |r| {
        if let Some(f) = take(&done) {
            f(r);
        }
    });
}

/// GET `url`: its answer's body ([`BODY_MAX`] at most), or why there is
/// none.
pub fn http_get(url: &str, on_done: impl FnOnce(Result<Vec<u8>, String>) + Send + 'static) {
    http_get_within(url, Reach::Any, BODY_MAX, on_done)
}

/// GET `url`, kept to `reach`: its answer's body, of `limit` bytes at
/// most, or why there is none (a status with the URL asked).
pub fn http_get_within(
    url: &str,
    reach: Reach,
    limit: u64,
    on_done: impl FnOnce(Result<Vec<u8>, String>) + Send + 'static,
) {
    let url = url.to_string();
    call(ehttp::Request::get(&url), reach, limit, move |r| {
        on_done(match r {
            Ok(r) if (200..=299).contains(&r.status) => Ok(r.body),
            Ok(r) => Err(format!("HTTP {} {url}", r.status)),
            Err(e) => Err(e.to_string()),
        })
    });
}

/// GET `url` (a file: of `limit` bytes at most, taking as long as data
/// keeps coming; kept to `reach`), its body given to `sink` as it comes;
/// then `on_done` with how it ended and where its redirects ended when
/// the answer says so (the vibeBMS proxy's `X-Final-Url`, a refusal's
/// too). It reports to
/// `progress`, and ends when that is cancelled, when `sink` fails, when
/// the body is larger than `limit` or when no data has come for
/// `bmseeker::hosts`' stall time (60 s).
pub fn stream(
    url: &str,
    reach: Reach,
    limit: u64,
    progress: Option<Arc<Progress>>,
    sink: impl FnMut(&[u8]) -> Result<(), String> + Send + 'static,
    on_done: impl FnOnce(Result<(), NetError>, Option<String>) + Send + 'static,
) {
    // (where the redirects ended)
    struct File<S, D> {
        sink: S,
        done: D,
        progress: Option<Arc<Progress>>,
        moved: Option<String>,
    }
    impl<S, D> Taker for File<S, D>
    where
        S: FnMut(&[u8]) -> Result<(), String> + Send + 'static,
        D: FnOnce(Result<(), NetError>, Option<String>) + Send + 'static,
    {
        fn take(&mut self, part: Part) -> Result<(), NetError> {
            match part {
                Part::Response(r) => {
                    self.moved = r.headers.get("x-final-url").map(str::to_string);
                    if !r.ok {
                        return Err(NetError::Status(r.status));
                    }
                    if let Some(p) = &self.progress {
                        p.start_file(r.headers.get("content-length").and_then(|l| l.parse().ok()));
                    }
                }
                Part::Chunk(c) => {
                    (self.sink)(&c).map_err(NetError::Other)?;
                    if let Some(p) = &self.progress {
                        p.add(c.len() as u64);
                    }
                }
            }
            Ok(())
        }
        fn done(self, end: Result<(), NetError>) {
            (self.done)(end, self.moved)
        }
    }
    let mut req = ehttp::Request::get(url);
    // (no time for the whole of it: a slow link's file comes too)
    req.timeout = None;
    let file = File {
        sink,
        done: on_done,
        progress: progress.clone(),
        moved: None,
    };
    receive(req, reach, limit, progress, file)
}

/// `host` is this computer.
pub fn loopback(host: &str) -> bool {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// The origin of a server's address (an IR server's, the event mirror's),
/// as `scheme://host:port`: `https`, or `http` on this computer (a key sent
/// over plain `http` can be read on the way). None for any other address,
/// and for one whose host is not plain to read (a user name in it,
/// characters a URL parser may take another way): no request goes there.
pub fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let default_port: u16 = match scheme.as_str() {
        "https" => 443,
        "http" => 80,
        _ => return None,
    };
    if rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let (host, port) = match authority.rfind(':') {
        Some(i) if !authority[i..].contains(']') => (&authority[..i], Some(&authority[i + 1..])),
        _ => (authority, None),
    };
    let port = match port {
        Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => p.parse().ok()?,
        Some(_) => return None,
        None => default_port,
    };
    let named = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    let v6 = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .is_some_and(|h| h.parse::<std::net::Ipv6Addr>().is_ok());
    if !(named || v6) || (scheme == "http" && !loopback(host)) {
        return None;
    }
    Some(format!("{scheme}://{}:{port}", host.to_ascii_lowercase()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::mpsc;

    /// A server giving `answers` in turn, one per connection; each request
    /// as it came (head and body) is sent back.
    pub(crate) fn serve(answers: Vec<&'static str>) -> (String, mpsc::Receiver<String>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for a in answers {
                let (mut s, _) = l.accept().unwrap();
                let mut got = Vec::new();
                let mut buf = [0u8; 4096];
                // the head, then as much body as it announces
                loop {
                    let n = s.read(&mut buf).unwrap();
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).to_lowercase();
                    let whole = text.find("\r\n\r\n").is_some_and(|end| {
                        let len = text
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .map_or(0, |n| n.trim().parse().unwrap());
                        got.len() >= end + 4 + len
                    });
                    if n == 0 || whole {
                        break;
                    }
                }
                let _ = tx.send(String::from_utf8_lossy(&got).into_owned());
                let _ = s.write_all(a.as_bytes());
            }
        });
        (url, rx)
    }

    fn send(req: ehttp::Request) -> Result<Response, NetError> {
        let (tx, rx) = mpsc::channel();
        exchange(req, move |r| {
            let _ = tx.send(r);
        });
        rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap()
    }

    #[test]
    fn an_exchange_keeps_the_status_headers_and_body() {
        let (url, seen) = serve(vec![
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 120\r\nContent-Length: 4\r\nConnection: close\r\n\r\nslow",
            "HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 304 Not Modified\r\nETag: \"v2\"\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: 37\r\nConnection: close\r\n\r\n{\"success\":false,\"description\":\"key\"}",
        ]);
        let r = send(request("GET", &format!("{url}/a"), &[], Vec::new())).unwrap();
        assert_eq!((r.status, r.body.as_slice()), (429, &b"slow"[..]));
        assert_eq!(r.headers.get("retry-after"), Some("120"));
        let got = seen.recv().unwrap();
        assert!(got.starts_with("GET /a HTTP/1.1"), "{got}");
        // vibeBMS names itself, as itself, after the HTTP library
        let ua = format!("user-agent: {}\r\n", user_agent().to_lowercase());
        assert!(got.to_lowercase().contains(&ua), "{got}");
        assert_eq!(
            user_agent(),
            format!("{} {PRODUCT}", bmseeker::config::HTTP_CLIENT)
        );
        assert!(PRODUCT.starts_with("vibeBMS/") && !user_agent().contains("Mozilla"));

        // a request that names itself keeps its own
        let own = vec![("User-Agent".to_string(), "tester/1".to_string())];
        let r = send(request("GET", &format!("{url}/b"), &own, Vec::new())).unwrap();
        assert_eq!(r.status, 429);
        assert_eq!(r.headers.get("Retry-After"), None);
        let got = seen.recv().unwrap().to_lowercase();
        assert!(got.contains("user-agent: tester/1\r\n"), "{got}");
        assert!(!got.contains("vibebms/"), "{got}");

        let tag = vec![("If-None-Match".to_string(), "\"v2\"".to_string())];
        let r = send(request("GET", &format!("{url}/c"), &tag, Vec::new())).unwrap();
        assert_eq!(r.status, 304);
        assert_eq!(r.headers.get("etag"), Some("\"v2\""));
        assert!(r.body.is_empty());
        assert!(seen
            .recv()
            .unwrap()
            .to_lowercase()
            .contains("if-none-match: \"v2\""));

        let headers = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("Authorization".to_string(), "Bearer k3y".to_string()),
        ];
        let body = br#"{"scores":[]}"#.to_vec();
        let r = send(request("POST", &format!("{url}/d"), &headers, body)).unwrap();
        assert_eq!(r.status, 401);
        assert_eq!(r.body, br#"{"success":false,"description":"key"}"#);
        let got = seen.recv().unwrap();
        assert!(got.starts_with("POST /d HTTP/1.1"), "{got}");
        assert!(got.to_lowercase().contains("authorization: bearer k3y"));
        assert!(got.ends_with(r#"{"scores":[]}"#));
    }

    #[test]
    fn an_exchange_without_an_answer_ends() {
        // a server that never answers: the watchdog ends it
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        let req = request("POST", &url, &[], b"{}".to_vec());
        exchange_within(req, Duration::from_millis(300), move |r| {
            let _ = tx.send(r);
        });
        let r = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(r.unwrap_err(), NetError::Stalled(0));
        drop(l);
        // nothing listens: the failure does not say the credentials
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        drop(l);
        let auth = vec![("Authorization".to_string(), "Bearer s3cret".to_string())];
        match send(request("GET", &url, &auth, Vec::new())) {
            Err(NetError::Other(e)) => assert!(!e.contains("s3cret"), "{e}"),
            r => panic!("{r:?}"),
        }
    }

    #[test]
    fn a_stream_ends_when_cancelled() {
        // 2 bytes of 10, then nothing
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/f", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let _ = s.read(&mut [0u8; 4096]);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nab");
            std::thread::sleep(std::time::Duration::from_secs(5));
        });
        let p = Progress::new();
        let (tx, rx) = std::sync::mpsc::channel();
        stream(
            &url,
            Reach::Any,
            BODY_MAX,
            Some(p.clone()),
            |_| Ok(()),
            move |r, _| {
                let _ = tx.send(r);
            },
        );
        let start = Instant::now();
        while p.bytes().0 < 2 && start.elapsed() < Duration::from_secs(5) {
            std::thread::yield_now();
        }
        assert_eq!(p.bytes(), (2, Some(10)));
        p.cancel();
        let r = rx.recv_timeout(std::time::Duration::from_secs(3));
        assert_eq!(r, Ok(Err(NetError::Cancelled)));
    }

    /// A server writing `head` and then `body` over and over until the
    /// client is gone: how many bytes it wrote is sent back.
    fn pour(head: &'static str, body: Vec<u8>) -> (String, mpsc::Receiver<usize>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/f", l.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let _ = s.read(&mut [0u8; 4096]);
            let _ = s.write_all(head.as_bytes());
            let mut n = 0;
            while n < 1 << 30 && s.write_all(&body).is_ok() {
                n += body.len();
            }
            let _ = tx.send(n);
        });
        (url, rx)
    }

    /// [`call`], but for the limit.
    fn call_within(url: &str, limit: u64) -> Result<Response, NetError> {
        let (tx, rx) = mpsc::channel();
        let whole = Whole(Response::default(), move |r| {
            let _ = tx.send(r);
        });
        receive(ehttp::Request::get(url), Reach::Any, limit, None, whole);
        rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap()
    }

    fn larger(r: Result<Response, NetError>) -> bool {
        matches!(&r, Err(NetError::Other(e)) if e.contains("larger than"))
    }

    /// An answer is read as far as its request allows, whatever the server
    /// says of its size or sends: one that would not end is let go of.
    #[test]
    fn an_answer_is_read_within_its_limit() {
        let ok = "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n0123456789";
        let (url, _) = serve(vec![ok, ok, ok]);
        let r = call_within(&url, 10).unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, &b"0123456789"[..]));
        // a size said that is too large: nothing of the body is read
        assert!(larger(call_within(&url, 9)));
        assert!(larger(call_within(&url, 0)));
        // no size said, and no end
        let (url, wrote) = pour(
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n",
            vec![b'x'; 64 << 10],
        );
        assert!(larger(call_within(&url, 1 << 20)));
        let wrote = wrote
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap();
        assert!(wrote < 64 << 20, "{wrote}");
        // a refusal's words are bounded as an answer's are
        let (url, _) = pour(
            "HTTP/1.1 500 No\r\nConnection: close\r\n\r\n",
            vec![b'x'; 64 << 10],
        );
        assert!(larger(call_within(&url, 1 << 20)));
    }

    /// A body is counted as decoded: a little gzip is not a little answer.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_compressed_answer_is_counted_as_it_decodes() {
        let gzip = |n: usize| {
            let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
            z.write_all(&vec![0u8; n]).unwrap();
            z.finish().unwrap()
        };
        let serve_gzip = |body: Vec<u8>| {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/f", l.local_addr().unwrap());
            std::thread::spawn(move || {
                let (mut s, _) = l.accept().unwrap();
                let _ = s.read(&mut [0u8; 4096]);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&body);
            });
            url
        };
        let small = gzip(1 << 20);
        assert!(small.len() < 4096);
        let r = call_within(&serve_gzip(small), 1 << 20).unwrap();
        assert_eq!(r.body.len(), 1 << 20);
        let bomb = gzip(256 << 20);
        assert!(bomb.len() < 1 << 20);
        assert!(larger(call_within(&serve_gzip(bomb), 1 << 20)));
    }

    /// A file's download is held to its size too.
    #[test]
    fn a_stream_is_read_within_its_limit() {
        let (url, wrote) = pour(
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n",
            vec![b'x'; 64 << 10],
        );
        let (tx, rx) = mpsc::channel();
        let got = Arc::new(Mutex::new(0u64));
        let sink = got.clone();
        stream(
            &url,
            Reach::Any,
            1 << 20,
            None,
            move |c| {
                *sink.lock().unwrap() += c.len() as u64;
                Ok(())
            },
            move |r, _| {
                let _ = tx.send(r);
            },
        );
        let r = rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
        assert!(
            matches!(&r, Err(NetError::Other(e)) if e.contains("larger than 1 MiB")),
            "{r:?}"
        );
        assert!(*got.lock().unwrap() <= 1 << 20);
        let wrote = wrote
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap();
        assert!(wrote < 64 << 20, "{wrote}");
    }

    /// What `native::run` gives of `req` through an agent with these
    /// times: the body, or why it ended; and how long it took.
    #[cfg(not(target_arch = "wasm32"))]
    fn run_with(
        req: ehttp::Request,
        answer_starts: Duration,
        stall: Duration,
    ) -> (Result<Vec<u8>, String>, Duration) {
        let agent = native::agent(answer_starts, stall);
        let got = Mutex::new((Vec::new(), None));
        let start = Instant::now();
        native::run(&agent, &req, &|part| {
            let mut g = got.lock().unwrap();
            match part {
                Ok(Part::Chunk(c)) => g.0.extend_from_slice(&c),
                Ok(Part::Response(_)) => {}
                Err(e) => g.1 = Some(e),
            }
            ControlFlow::Continue(())
        });
        let (body, failed) = got.into_inner().unwrap();
        (failed.map_or(Ok(body), Err), start.elapsed())
    }

    /// A server that sends `parts` of an answer, waiting `pause` before
    /// each, then keeps the connection open for a while.
    #[cfg(not(target_arch = "wasm32"))]
    fn drip(parts: Vec<&'static str>, pause: Duration) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/f", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let _ = s.read(&mut [0u8; 4096]);
            for p in parts {
                std::thread::sleep(pause);
                let _ = s.write_all(p.as_bytes());
            }
            std::thread::sleep(Duration::from_secs(20));
        });
        url
    }

    /// Natively a request's thread ends by itself: when the server does
    /// not begin its answer, and when the answer stops coming. A body may
    /// take any time while it keeps coming, unless its request has a time
    /// for the whole of it.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_server_has_so_long() {
        let ms = Duration::from_millis;
        let soon = Duration::from_secs(10);
        // never answers
        let (r, took) = run_with(ehttp::Request::get(drip(vec![], ms(0))), ms(300), ms(5000));
        assert!(r.unwrap_err().contains("timeout"));
        assert!(took < soon, "{took:?}");
        // begins, then nothing
        let head = "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\n";
        let (r, took) = run_with(
            ehttp::Request::get(drip(vec![head, "ab"], ms(0))),
            ms(5000),
            ms(300),
        );
        assert!(r.unwrap_err().contains("timeout"));
        assert!(took < soon, "{took:?}");
        // slowly, but it comes: longer in all than a stall, and than the
        // time a whole body has where a request sets one
        let parts = vec![head, "ab", "cd", "ef"];
        let mut slow = ehttp::Request::get(drip(parts.clone(), ms(200)));
        slow.timeout = None;
        let (r, took) = run_with(slow, ms(5000), ms(500));
        assert_eq!(r.unwrap(), b"abcdef");
        assert!(took >= ms(600), "{took:?}");
        let mut timed = ehttp::Request::get(drip(parts, ms(200)));
        timed.timeout = Some(ms(300));
        let (r, _) = run_with(timed, ms(5000), ms(500));
        assert!(r.unwrap_err().contains("timeout"));
    }

    /// The HTTP library's name kept first is the one this build's ureq
    /// sends by itself (vibeBMS's lockfile's version, which ehttp and
    /// bmseeker share): bmseeker's `HTTP_CLIENT` must say it.
    #[test]
    fn the_http_library_named_is_the_one_built() {
        let (url, seen) = serve(vec!["HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n"]);
        let (tx, rx) = mpsc::channel();
        // (not through `identified`: ureq's own User-Agent)
        ehttp::fetch(ehttp::Request::get(format!("{url}/a")), move |r| {
            let _ = tx.send(r.map(|r| r.status));
        });
        let got = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(got, Ok(204));
        let head = seen.recv().unwrap();
        let ua = head.lines().find_map(|l| {
            l.to_ascii_lowercase()
                .starts_with("user-agent:")
                .then(|| l[11..].trim().to_string())
        });
        assert_eq!(
            ua.as_deref(),
            Some(bmseeker::config::HTTP_CLIENT),
            "{head}: bmseeker's config::HTTP_CLIENT is not this build's ureq"
        );
    }

    /// The hosts that are this machine or a network of its own, by name
    /// and by address, however the address is written (as BMSeeker's
    /// downloads take them).
    #[test]
    fn local_hosts() {
        for h in [
            "localhost",
            "LocalHost.",
            "a.localhost",
            "127.0.0.1",
            "127.8.9.1",
            "0.0.0.0",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.255",
            "255.255.255.255",
            "[::1]",
            "::1",
            "[::]",
            "[fe80::1]",
            "[fd00::1]",
            "[fc00::1]",
            "[::ffff:127.0.0.1]",
            "[::ffff:192.168.0.1]",
            // reserved: tests between networks, later use
            "198.18.0.1",
            "198.19.255.255",
            "240.0.0.1",
            "254.1.2.3",
            // IPv6 that stands for such an IPv4 address
            "[::127.0.0.1]",
            "[::10.0.0.1]",
            "[64:ff9b::127.0.0.1]",
            "[64:ff9b::a9fe:a9fe]",
            "[64:ff9b::192.168.1.1]",
            "[2002:7f00:1::1]",
            "[2002:c0a8:101::]",
            "[2002:a9fe:a9fe:1:2:3:4:5]",
            // translated as a network sees fit
            "[64:ff9b:1::1]",
            "[64:ff9b:1:ffff::8.8.8.8]",
            // what a resolver reads as an address
            "2130706433",
            "0x7f000001",
            "127.1",
            "0x7f.0.0.1",
            "",
        ] {
            assert!(local_host(h), "{h}");
        }
        for h in [
            "example.com",
            "localhost.example.com",
            "8.8.8.8",
            "172.32.0.1",
            "100.128.0.1",
            "192.169.1.1",
            "[2001:db8::1]",
            "[::ffff:8.8.8.8]",
            "198.17.255.255",
            "198.20.0.1",
            "239.255.255.255",
            "[::8.8.8.8]",
            "[64:ff9b::8.8.8.8]",
            "[64:ff9b:2::1]",
            "[2002:808:808::1]",
            "[2003::1]",
            "1drv.ms",
            "a.0x.dev",
        ] {
            assert!(!local_host(h), "{h}");
        }
    }

    /// The player's own host is kept only when they wrote a local one: a
    /// name on the internet is checked as every other is, by where it
    /// resolves to.
    #[test]
    fn a_players_own_host() {
        let own = |u: &str| match Reach::given(u) {
            Reach::Public { own } => own,
            Reach::Any => panic!("{u}"),
        };
        assert_eq!(
            own("http://127.0.0.1:8080/t/").as_deref(),
            Some("127.0.0.1:8080")
        );
        assert_eq!(own(" http://LocalHost/t").as_deref(), Some("localhost:80"));
        assert_eq!(
            own("https://192.168.1.5/t").as_deref(),
            Some("192.168.1.5:443")
        );
        assert_eq!(own("http://[::1]:9/t").as_deref(), Some("[::1]:9"));
        for public in [
            "https://table.example/t.html",
            "http://8.8.8.8/",
            "not an address",
        ] {
            assert_eq!(own(public), None, "{public}");
        }
    }

    /// Where a redirect leads: read against the address it answered, a
    /// web address, and never from https to http.
    #[test]
    fn redirects() {
        let to = |from: &str, status: u16, loc: &str| {
            native::redirect(from, status, Some(loc.as_bytes()))
        };
        assert_eq!(to("https://a.example/t/p.html", 200, "/x"), None);
        assert_eq!(native::redirect("https://a.example/", 302, None), None);
        assert_eq!(
            to("https://a.example/t/p.html", 302, "h.json"),
            Some(Ok("https://a.example/t/h.json".into()))
        );
        assert_eq!(
            to("http://a.example/", 301, "https://b.example/d"),
            Some(Ok("https://b.example/d".into()))
        );
        assert_eq!(
            to("http://a.example/", 308, "http://b.example/d"),
            Some(Ok("http://b.example/d".into()))
        );
        assert_eq!(
            to("https://a.example/", 303, " //b.example/d "),
            Some(Ok("https://b.example/d".into()))
        );
        for (from, loc) in [
            ("https://a.example/", "http://a.example/"),
            ("HTTPS://a.example/", "http://b.example/d"),
            ("https://a.example/", "file:///etc/passwd"),
            ("https://a.example/", "javascript:alert(1)"),
        ] {
            assert!(matches!(to(from, 307, loc), Some(Err(_))), "{from} → {loc}");
        }
    }

    /// A name that resolves to this machine is not connected to, whatever
    /// it is called: the address it gives is checked, not only the name.
    #[test]
    fn a_name_that_resolves_to_this_machine_is_not_asked() {
        use ureq::unversioned::resolver::{DefaultResolver, Resolver};
        use ureq::unversioned::transport::NextTimeout;
        let public = native::Public(DefaultResolver::default());
        let config = ureq::config::Config::default();
        let uri: ureq::http::Uri = "http://localhost:9/".parse().unwrap();
        let r = public.resolve(&uri, &config, NextTimeout::default());
        assert!(
            matches!(&r, Err(ureq::Error::Other(e)) if e.to_string() == native::LOCAL),
            "{r:?}"
        );
        assert!(DefaultResolver::default()
            .resolve(&uri, &config, NextTimeout::default())
            .is_ok());
    }

    /// GET `url` kept to the player's address `given`: the body, or why
    /// there is none.
    fn get_given(url: &str, given: &str) -> Result<Vec<u8>, String> {
        let (tx, rx) = mpsc::channel();
        http_get_within(url, Reach::given(given), BODY_MAX, move |r| {
            let _ = tx.send(r);
        });
        rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap()
    }

    /// An address the player gave on this machine is asked, and its
    /// redirects on it; a redirect to another host of this machine is not
    /// followed, and nor is any address on it when the player's is on the
    /// internet.
    #[test]
    fn a_public_request_asks_no_other_local_host() {
        let ok = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
        let (url, _) = serve(vec![ok]);
        assert_eq!(get_given(&format!("{url}/f"), &url).unwrap(), b"ok");
        // a redirect on the same host and port
        let (url, _) = serve(vec![
            "HTTP/1.1 302 Found\r\nLocation: /g\r\nContent-Length: 0\r\n\r\n",
            ok,
        ]);
        assert_eq!(get_given(&format!("{url}/f"), &url).unwrap(), b"ok");
        // to another host of this machine: never asked
        let (other, asked) = serve(vec![ok]);
        let other = other.replace("127.0.0.1", "localhost");
        let moved =
            format!("HTTP/1.1 302 Found\r\nLocation: {other}/f\r\nContent-Length: 0\r\n\r\n");
        let (url, _) = serve(vec![Box::leak(moved.into_boxed_str())]);
        let e = get_given(&format!("{url}/f"), &url).unwrap_err();
        assert!(e.contains(native::LOCAL), "{e}");
        // the player's address on the internet: nothing of this machine
        let e = get_given(&format!("{url}/f"), "https://table.example/").unwrap_err();
        assert!(e.contains(native::LOCAL), "{e}");
        assert!(asked
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err());
        // as it was for an address that may be anywhere
        assert_eq!(get_given_any(&format!("{other}/f")).unwrap(), b"ok");
    }

    fn get_given_any(url: &str) -> Result<Vec<u8>, String> {
        let (tx, rx) = mpsc::channel();
        http_get(url, move |r| {
            let _ = tx.send(r);
        });
        rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap()
    }

    #[test]
    fn origins() {
        let o = |u: &str| origin(u);
        assert_eq!(
            o("https://IR.example/api/").as_deref(),
            Some("https://ir.example:443")
        );
        assert_eq!(
            o(" HTTPS://ir.example:8443?x#y").as_deref(),
            Some("https://ir.example:8443")
        );
        // plain http: this computer only
        assert_eq!(
            o("http://127.0.0.1:8080/api").as_deref(),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(
            o("http://localhost").as_deref(),
            Some("http://localhost:80")
        );
        assert_eq!(o("http://[::1]:9/").as_deref(), Some("http://[::1]:9"));
        assert_eq!(
            o("https://[2001:db8::1]").as_deref(),
            Some("https://[2001:db8::1]:443")
        );
        for bad in [
            "http://ir.example/api",
            "http://127.0.0.1.evil.example/",
            "ftp://ir.example",
            "ir.example",
            "",
            // not plainly one host
            "https://user:key@ir.example/",
            "https://ir.example@evil.example/",
            "https://ir.example\\@evil.example/",
            "https://ir.example:443@evil.example",
            "https://ir.example:x/",
            "https://ir.example:/",
            "https://ir.example:99999/",
            "https://ir%2eexample/",
            "https://ir.exa mple/",
            "https://[::1/",
            "https:///api",
        ] {
            assert_eq!(o(bad), None, "{bad}");
        }
    }
}
