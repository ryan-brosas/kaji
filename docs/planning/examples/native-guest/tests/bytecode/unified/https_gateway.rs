//! Trusted HTTPS lifecycle exercise. Each gateway serves one fixture instance.
//! The in-memory issuer and registry are test doubles for the production authority.
use super::*;
use axum::{
    Extension, Router,
    body::{Body, Bytes, to_bytes},
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, Request as HttpRequest, StatusCode as Status, header::AUTHORIZATION},
    routing::post,
};
use hyper::client::conn::http2::{SendRequest, handshake};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    service::TowerToHyperService,
};
use rcgen::PublicKeyData;
use std::{collections::BTreeSet, sync::Mutex, time::SystemTime};
use tokio_rustls::{TlsAcceptor, TlsConnector};

const REDEEM: &str = "/v1/enrollments/redeem";
const ROTATE: &str = "/v1/identities/rotate";
const ACTIVATE: &str = "/v1/identities/activate";
const RENEW: &str = "/v1/attempts/renew";
const LEAF_TTL: u32 = 600;
const LIMIT: usize = 8192;
type Shared = Arc<Mutex<Registry>>;
type HttpResult<T> = std::result::Result<T, Status>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Peer(Hash);

struct Leaf {
    peer: Peer,
    expires: u32,
    request: Hash,
    der: Vec<u8>,
}

struct Registry {
    signer: Issuer,
    ticket: Option<Hash>,
    used_keys: BTreeSet<Hash>,
    active: Option<Leaf>,
    candidate: Option<Leaf>,
    revoked: bool,
    clock_base: SystemTime,
    now: u32,
    allocation_end: u32,
    ledger: Connection,
}

impl Registry {
    fn eligible(&self) -> HttpResult<()> {
        if self.revoked || self.now >= self.allocation_end {
            return Err(Status::FORBIDDEN);
        }
        Ok(())
    }

    fn require_active(&self, peer: Peer) -> HttpResult<()> {
        self.eligible()?;
        self.active
            .as_ref()
            .filter(|leaf| leaf.peer == peer && self.now < leaf.expires)
            .map(|_| ())
            .ok_or(Status::FORBIDDEN)
    }

    fn stage(&mut self, request: &[u8]) -> HttpResult<Vec<u8>> {
        self.eligible()?;
        if let Some(pending) = &self.candidate {
            return if pending.request == hash(request) && self.now < pending.expires {
                Ok(pending.der.clone())
            } else {
                Err(Status::CONFLICT)
            };
        }
        let mut csr = worker_request(request).map_err(|_| Status::BAD_REQUEST)?;
        let public_key = hash(&csr.public_key.subject_public_key_info());
        if self.used_keys.contains(&public_key) {
            return Err(Status::CONFLICT);
        }
        let expires = self.now.saturating_add(LEAF_TTL).min(self.allocation_end);
        csr.params.subject_alt_names = vec![rcgen::SanType::URI(
            format!("spiffe://kaji.test/projects/fixture/workers/{TARGET}")
                .try_into()
                .unwrap(),
        )];
        csr.params.not_before = (self.clock_base - Duration::from_secs(30)).into();
        csr.params.not_after = (self.clock_base + Duration::from_secs(expires.into())).into();
        let der = csr.signed_by(&self.signer).unwrap().der().to_vec();
        self.used_keys.insert(public_key);
        self.candidate = Some(Leaf {
            peer: Peer(hash(&der)),
            expires,
            request: hash(request),
            der: der.clone(),
        });
        Ok(der)
    }

    fn activate(&mut self, peer: Peer) -> HttpResult<()> {
        self.eligible()?;
        if self.require_active(peer).is_ok() {
            return Ok(());
        }
        if self
            .active
            .as_ref()
            .is_some_and(|leaf| self.now >= leaf.expires)
            || !self
                .candidate
                .as_ref()
                .is_some_and(|leaf| leaf.peer == peer && self.now < leaf.expires)
        {
            return Err(Status::FORBIDDEN);
        }
        self.active = self.candidate.take();
        Ok(())
    }

    // Administrative action. There is deliberately no worker route to this method.
    fn revoke(&mut self) {
        self.revoked = true;
        self.ticket = None;
        self.candidate = None;
        self.active = None;
    }
}

async fn redeem(
    State(shared): State<Shared>,
    headers: HeaderMap,
    request: Bytes,
) -> HttpResult<Vec<u8>> {
    let token = headers.get(AUTHORIZATION).ok_or(Status::UNAUTHORIZED)?;
    let mut registry = shared.lock().unwrap();
    if registry.ticket != Some(hash(token.as_bytes())) {
        return Err(Status::UNAUTHORIZED);
    }
    let leaf = registry.stage(&request)?;
    registry.ticket = None;
    Ok(leaf)
}

async fn rotate(
    State(shared): State<Shared>,
    Extension(peer): Extension<Peer>,
    request: Bytes,
) -> HttpResult<Vec<u8>> {
    let mut registry = shared.lock().unwrap();
    registry.require_active(peer)?;
    registry.stage(&request)
}

async fn activate(
    State(shared): State<Shared>,
    Extension(peer): Extension<Peer>,
) -> HttpResult<Status> {
    shared.lock().unwrap().activate(peer)?;
    Ok(Status::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Renewal {
    epoch: u32,
    seq: u32,
}

async fn renew_attempt(
    State(shared): State<Shared>,
    Extension(peer): Extension<Peer>,
    body: Bytes,
) -> HttpResult<String> {
    let Renewal { epoch, seq } = serde_json::from_slice(&body).map_err(|_| Status::BAD_REQUEST)?;
    let mut registry = shared.lock().unwrap();
    registry.require_active(peer)?;
    let now = registry.now;
    renew(&mut registry.ledger, epoch, seq, now)
        .map(|until| until.to_string())
        .map_err(|_| Status::CONFLICT)
}

async fn listen(mut tls: Arc<ServerConfig>, routes: Router) -> SocketAddr {
    Arc::get_mut(&mut tls).unwrap().alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = TlsAcceptor::from(tls);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            let routes = routes.clone();
            tokio::spawn(async move {
                let Ok(Ok(stream)) = tokio::time::timeout(TIMEOUT, acceptor.accept(tcp)).await
                else {
                    return;
                };
                let session = stream.get_ref().1;
                if session.alpn_protocol() != Some(b"h2") {
                    return;
                }
                let app = match session.peer_certificates().and_then(|c| c.first()) {
                    Some(leaf) => routes.layer(Extension(Peer(hash(leaf)))),
                    None => routes,
                };
                let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                    .max_concurrent_streams(8)
                    .max_header_list_size(8192)
                    .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app))
                    .await;
            });
        }
    });
    addr
}

struct Channel(SendRequest<Body>);

impl Channel {
    async fn open(addr: SocketAddr, mut config: Arc<ClientConfig>) -> Self {
        Arc::get_mut(&mut config).unwrap().alpn_protocols = vec![b"h2".to_vec()];
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        tcp.set_nodelay(true).unwrap();
        let tls = TlsConnector::from(config)
            .connect("localhost".try_into().unwrap(), tcp)
            .await
            .unwrap();
        assert_eq!(tls.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));
        let (tx, driver) = handshake(TokioExecutor::new(), TokioIo::new(tls))
            .await
            .unwrap();
        tokio::spawn(driver);
        Self(tx)
    }

    async fn call(
        &mut self,
        path: &str,
        token: Option<&str>,
        body: impl Into<Body>,
        expected: Status,
    ) -> Bytes {
        let mut request = HttpRequest::post(format!("https://localhost{path}"));
        if let Some(token) = token {
            request = request.header(AUTHORIZATION, token);
        }
        let response = self
            .0
            .send_request(request.body(body.into()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{path}");
        to_bytes(Body::new(response.into_body()), LIMIT)
            .await
            .unwrap()
    }

    async fn activate(&mut self, expected: Status) {
        self.call(ACTIVATE, None, (), expected).await;
    }

    async fn renew(&mut self, seq: u32, expected: Status) -> Bytes {
        self.call(
            RENEW,
            None,
            serde_json::json!({"epoch":2,"seq":seq}).to_string(),
            expected,
        )
        .await
    }
}

fn request(key: &KeyPair) -> Vec<u8> {
    CertificateParams::default()
        .serialize_request(key)
        .unwrap()
        .der()
        .to_vec()
}

struct Fixture {
    shared: Shared,
    roots: RootCertStore,
    bootstrap: Channel,
    ticket: String,
    worker: SocketAddr,
}

impl Fixture {
    async fn start(allocation_end: u32) -> Self {
        let servers = ca("fixture server");
        let signer = ca("fixture worker");
        let tls = server_config(&servers, Some(&signer));
        let roots = roots(servers.der().clone());
        let mut entropy = [0; 16];
        SystemRandom::new().fill(&mut entropy).unwrap();
        let ticket = format!("Bearer {:032x}", u128::from_be_bytes(entropy));
        let ledger = Connection::open_in_memory().unwrap();
        freeze(&ledger, b"checkpoint");
        promote(&ledger, TARGET, b"checkpoint", Recovery::RepeatLookup).unwrap();
        grant(&ledger);
        ledger
            .execute(
                "UPDATE lease SET hard_end=min(hard_end,?), expires=min(expires,?)",
                [allocation_end; 2],
            )
            .unwrap();
        let shared = Arc::new(Mutex::new(Registry {
            signer,
            ticket: Some(hash(ticket.as_bytes())),
            active: None,
            candidate: None,
            revoked: false,
            clock_base: SystemTime::now(),
            now: 0,
            allocation_end,
            used_keys: BTreeSet::new(),
            ledger,
        }));
        let registrar = Router::new()
            .route(REDEEM, post(redeem))
            .layer(DefaultBodyLimit::max(LIMIT))
            .with_state(shared.clone());
        let routes = Router::new()
            .route(ACTIVATE, post(activate))
            .route(ROTATE, post(rotate))
            .route(RENEW, post(renew_attempt))
            .layer(DefaultBodyLimit::max(LIMIT))
            .with_state(shared.clone());
        let registration = listen(server_config(&servers, None), registrar).await;
        let worker = listen(tls, routes).await;
        let bootstrap = Channel::open(registration, client_config(&roots, None)).await;
        Self {
            shared,
            roots,
            bootstrap,
            worker,
            ticket,
        }
    }

    async fn connect(&self, leaf: Bytes, key: &KeyPair) -> Channel {
        Channel::open(
            self.worker,
            client_config(&self.roots, Some((leaf.to_vec(), key))),
        )
        .await
    }

    async fn enroll(&mut self, key: &KeyPair) -> Channel {
        let leaf = self
            .bootstrap
            .call(REDEEM, Some(&self.ticket), request(key), Status::OK)
            .await;
        self.connect(leaf, key).await
    }
}

fn run_https(test: impl std::future::Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async { tokio::time::timeout(TIMEOUT, test).await.unwrap() });
}

#[test]
fn bootstrap_is_bounded_and_cannot_access_worker_routes() {
    run_https(async {
        let mut f = Fixture::start(3600).await;
        let key = KeyPair::generate().unwrap();
        f.bootstrap
            .call(RENEW, Some(&f.ticket), (), Status::NOT_FOUND)
            .await;
        f.bootstrap
            .call(REDEEM, None, request(&key), Status::UNAUTHORIZED)
            .await;
        f.bootstrap
            .call(
                REDEEM,
                Some(&f.ticket),
                vec![0u8; LIMIT + 1],
                Status::PAYLOAD_TOO_LARGE,
            )
            .await;
        f.bootstrap
            .call(REDEEM, Some(&f.ticket), "invalid", Status::BAD_REQUEST)
            .await;
        let mut first = f.enroll(&key).await;
        f.bootstrap
            .call(REDEEM, Some(&f.ticket), request(&key), Status::UNAUTHORIZED)
            .await;
        first
            .call(REDEEM, Some(&f.ticket), (), Status::NOT_FOUND)
            .await;
        first.renew(1, Status::FORBIDDEN).await;
        first.activate(Status::NO_CONTENT).await;
        first.renew(1, Status::OK).await;
    });
}

#[test]
fn vps_rotation_fences_the_old_connection_and_preserves_the_lease() {
    run_https(async {
        let mut f = Fixture::start(3600).await;
        let key = KeyPair::generate().unwrap();
        let mut old = f.enroll(&key).await;
        old.activate(Status::NO_CONTENT).await;
        old.call(ROTATE, None, request(&key), Status::CONFLICT)
            .await;
        let next = KeyPair::generate().unwrap();
        let csr = request(&next);
        let leaf = old.call(ROTATE, None, csr.clone(), Status::OK).await;
        assert_eq!(old.call(ROTATE, None, csr, Status::OK).await, leaf);
        old.call(
            ROTATE,
            None,
            request(&KeyPair::generate().unwrap()),
            Status::CONFLICT,
        )
        .await;
        let mut new = f.connect(leaf, &next).await;
        new.renew(1, Status::FORBIDDEN).await;
        f.shared.lock().unwrap().now = 10;
        assert_eq!(old.renew(1, Status::OK).await, "40");
        new.activate(Status::NO_CONTENT).await;
        new.activate(Status::NO_CONTENT).await;
        old.renew(2, Status::FORBIDDEN).await;
        old.activate(Status::FORBIDDEN).await;
        f.shared.lock().unwrap().now = 15;
        assert_eq!(new.renew(1, Status::OK).await, "40");
        assert_eq!(new.renew(2, Status::OK).await, "45");
    });
}

#[test]
fn revocation_blocks_active_and_staged_generations_on_open_connections() {
    run_https(async {
        let mut f = Fixture::start(3600).await;
        let mut old = f.enroll(&KeyPair::generate().unwrap()).await;
        old.activate(Status::NO_CONTENT).await;
        let next = KeyPair::generate().unwrap();
        let leaf = old.call(ROTATE, None, request(&next), Status::OK).await;
        let mut new = f.connect(leaf, &next).await;
        old.renew(1, Status::OK).await;
        f.shared.lock().unwrap().revoke();
        old.renew(1, Status::FORBIDDEN).await;
        old.call(ROTATE, None, request(&next), Status::FORBIDDEN)
            .await;
        new.activate(Status::FORBIDDEN).await;
        new.renew(2, Status::FORBIDDEN).await;
    });
}

#[test]
fn disposable_deadline_caps_the_certificate_and_lease() {
    run_https(async {
        let mut f = Fixture::start(42).await;
        let key = KeyPair::generate().unwrap();
        let csr = CertificateParams::new(vec!["local-label.test".into()])
            .unwrap()
            .serialize_request(&key)
            .unwrap()
            .der()
            .to_vec();
        let leaf = f
            .bootstrap
            .call(REDEEM, Some(&f.ticket), csr, Status::OK)
            .await;
        let (_, cert) = x509_parser::parse_x509_certificate(&leaf).unwrap();
        let start = f
            .shared
            .lock()
            .unwrap()
            .clock_base
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(cert.validity().not_after.timestamp() as u64, start + 42);
        let san = cert.subject_alternative_name().unwrap().unwrap();
        assert_eq!(
            san.value.general_names,
            [x509_parser::extensions::GeneralName::URI(
                "spiffe://kaji.test/projects/fixture/workers/worker-b/boot-1"
            )]
        );
        let usage = cert.extended_key_usage().unwrap().unwrap();
        assert!(usage.value.client_auth && !usage.value.server_auth);
        let mut worker = f.connect(leaf, &key).await;
        worker.activate(Status::NO_CONTENT).await;
        f.shared.lock().unwrap().now = 15;
        assert_eq!(worker.renew(1, Status::OK).await, "42");
        f.shared.lock().unwrap().now = 42;
        worker.renew(2, Status::FORBIDDEN).await;
        worker
            .call(
                ROTATE,
                None,
                request(&KeyPair::generate().unwrap()),
                Status::FORBIDDEN,
            )
            .await;
    });
}

#[test]
fn active_leaf_can_expire_before_a_resident_workers_allocation() {
    run_https(async {
        let mut f = Fixture::start(3600).await;
        let mut worker = f.enroll(&KeyPair::generate().unwrap()).await;
        worker.activate(Status::NO_CONTENT).await;
        f.shared.lock().unwrap().now = LEAF_TTL;
        worker.activate(Status::FORBIDDEN).await;
        worker
            .call(
                ROTATE,
                None,
                request(&KeyPair::generate().unwrap()),
                Status::FORBIDDEN,
            )
            .await;
    });
}

#[test]
fn anonymous_worker_gets_no_http2_service() {
    use tokio::io::AsyncReadExt;
    run_https(async {
        let f = Fixture::start(3600).await;
        let mut client = client_config(&f.roots, None);
        Arc::get_mut(&mut client).unwrap().alpn_protocols = vec![b"h2".to_vec()];
        let tcp = tokio::net::TcpStream::connect(f.worker).await.unwrap();
        // A TLS 1.3 client can observe the rejection on its first read.
        if let Ok(mut stream) = TlsConnector::from(client)
            .connect("localhost".try_into().unwrap(), tcp)
            .await
        {
            assert!(!matches!(stream.read(&mut [0u8;1]).await, Ok(n) if n > 0));
        }
    });
}
