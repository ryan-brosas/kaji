//! Trusted loopback exercise. One enrollment, one target and one checkpoint per run.
//! TLS protects length-prefixed test frames. The production binding is HTTPS.
#[path = "https_gateway.rs"]
mod https_gateway;
use super::*;
use aws_lc_rs::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use rcgen::{
    BasicConstraints, CertificateParams, CertificateSigningRequestParams, CertifiedIssuer, DnType,
    ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose,
};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
    server::WebPkiClientVerifier,
    version::TLS13,
};
use std::{net::SocketAddr, sync::Arc};

type Issuer = CertifiedIssuer<'static, KeyPair>;
type Client = StreamOwned<ClientConnection, TcpStream>;
type Server = StreamOwned<ServerConnection, TcpStream>;
type Hash = [u8; 32];

fn hash(bytes: &[u8]) -> Hash {
    digest::digest(&digest::SHA256, bytes)
        .as_ref()
        .try_into()
        .unwrap()
}

fn key_der(key: &KeyPair) -> PrivateKeyDer<'static> {
    PrivatePkcs8KeyDer::from(key.serialize_der()).into()
}

fn ca(name: &str) -> Issuer {
    let mut p = CertificateParams::default();
    p.distinguished_name.push(DnType::CommonName, name);
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    CertifiedIssuer::self_signed(p, KeyPair::generate().unwrap()).unwrap()
}

fn roots(cert: CertificateDer<'static>) -> RootCertStore {
    let mut store = RootCertStore::empty();
    store.add(cert).unwrap();
    store
}

fn socket(tcp: TcpStream) -> TcpStream {
    tcp.set_read_timeout(Some(TIMEOUT)).unwrap();
    tcp.set_write_timeout(Some(TIMEOUT)).unwrap();
    tcp.set_nodelay(true).unwrap();
    tcp
}

fn worker_request(request: &[u8]) -> Result<CertificateSigningRequestParams> {
    let mut csr =
        CertificateSigningRequestParams::from_der(&request.into()).map_err(|_| "invalid CSR")?;
    // Only the verified key survives. The authority chooses identity and purpose.
    csr.params = CertificateParams::default();
    csr.params
        .distinguished_name
        .push(DnType::CommonName, TARGET);
    csr.params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    Ok(csr)
}

struct Registrar {
    ca: Issuer,
    ticket: Option<Hash>,
    enrolled: Option<Hash>,
}

impl Registrar {
    fn issue(&mut self, token: &[u8], request: &[u8]) -> Result<Vec<u8>> {
        if self.ticket != Some(hash(token)) {
            return Err("invalid enrollment");
        }
        let csr = worker_request(request)?;
        let leaf = csr.signed_by(&self.ca).unwrap().der().to_vec();
        self.ticket = None;
        self.enrolled = Some(hash(&leaf));
        Ok(leaf)
    }
}

fn server_config(authority: &Issuer, workers: Option<&Issuer>) -> Arc<ServerConfig> {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(vec!["localhost".into()]).unwrap();
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let leaf = params.signed_by(&key, authority).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&TLS13])
        .unwrap();
    let builder = match workers {
        Some(issuer) => builder.with_client_cert_verifier(
            WebPkiClientVerifier::builder_with_provider(
                Arc::new(roots(issuer.der().clone())),
                provider,
            )
            .build()
            .unwrap(),
        ),
        None => builder.with_no_client_auth(),
    };
    let mut config = builder
        .with_single_cert(vec![leaf.der().clone()], key_der(&key))
        .unwrap();
    config.send_tls13_tickets = 0;
    Arc::new(config)
}

fn client_config(root: &RootCertStore, id: Option<(Vec<u8>, &KeyPair)>) -> Arc<ClientConfig> {
    let builder = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&TLS13])
    .unwrap()
    .with_root_certificates(root.clone());
    Arc::new(match id {
        Some((cert, key)) => builder
            .with_client_auth_cert(vec![cert.into()], key_der(key))
            .unwrap(),
        None => builder.with_no_client_auth(),
    })
}

fn connect(addr: SocketAddr, config: Arc<ClientConfig>) -> Client {
    let conn = ClientConnection::new(config, "localhost".try_into().unwrap()).unwrap();
    StreamOwned::new(
        conn,
        socket(TcpStream::connect_timeout(&addr, TIMEOUT).unwrap()),
    )
}

fn authenticate(
    tcp: TcpStream,
    config: Arc<ServerConfig>,
    enrollment: Option<Hash>,
) -> Result<Server> {
    let mut stream = StreamOwned::new(ServerConnection::new(config).unwrap(), socket(tcp));
    while stream.conn.is_handshaking() {
        stream
            .conn
            .complete_io(&mut stream.sock)
            .map_err(|_| "TLS rejected")?;
    }
    let leaf = stream
        .conn
        .peer_certificates()
        .and_then(|chain| chain.first())
        .ok_or("missing identity")?;
    if enrollment != Some(hash(leaf)) {
        return Err("inactive identity");
    }
    Ok(stream)
}

const PART: usize = 1024;

#[derive(Serialize, Deserialize)]
struct Manifest {
    root: Hash,
    bytes: usize,
    parts: Vec<Hash>,
}

impl Manifest {
    fn new(body: &[u8]) -> Self {
        Self {
            root: hash(body),
            bytes: body.len(),
            parts: body.chunks(PART).map(hash).collect(),
        }
    }

    fn check(&self, index: usize, bytes: &[u8]) -> Result<()> {
        if self.bytes > MAX_FRAME
            || self.parts.len() != self.bytes.div_ceil(PART)
            || self.parts.get(index) != Some(&hash(bytes))
            || bytes.len() != PART.min(self.bytes - index * PART)
        {
            return Err("invalid part");
        }
        Ok(())
    }

    fn prefix(&self, db: &Connection) -> Result<Vec<u8>> {
        let mut stmt = db
            .prepare("SELECT i,body FROM parts WHERE root=? ORDER BY i")
            .unwrap();
        let mut rows = stmt.query([self.root]).unwrap();
        let mut body = Vec::new();
        while let Some(row) = rows.next().unwrap() {
            let i: usize = row.get(0).unwrap();
            if i != body.len().div_ceil(PART) {
                return Err("gap");
            }
            let part: Vec<u8> = row.get(1).unwrap();
            self.check(i, &part)?;
            body.extend(part);
        }
        Ok(body)
    }
}

fn store(path: &str) -> Connection {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS parts(root BLOB,i INTEGER,body BLOB,PRIMARY KEY(root,i));",
    )
    .unwrap();
    db
}

// Parent gives the child only a public trust root and a random one-use ticket via stdin.
pub(super) fn serve(
    mut accept: impl FnMut() -> TcpStream,
    mut pipe: impl Write,
    body: &[u8],
) -> Server {
    let authority = ca("fixture server CA");
    let mut ticket = [0u8; 32];
    SystemRandom::new().fill(&mut ticket).unwrap();
    let mut registrar = Registrar {
        ca: ca("fixture worker CA"),
        ticket: Some(hash(&ticket)),
        enrolled: None,
    };
    send(&mut pipe, authority.der());
    send(&mut pipe, &ticket);
    drop(pipe);
    let mut bootstrap = StreamOwned::new(
        ServerConnection::new(server_config(&authority, None)).unwrap(),
        socket(accept()),
    );
    let cert = registrar
        .issue(&receive(&mut bootstrap), &receive(&mut bootstrap))
        .unwrap();
    send(&mut bootstrap, &cert);
    drop(bootstrap);

    let config = server_config(&authority, Some(&registrar.ca));
    let manifest = Manifest::new(body);
    assert!(manifest.parts.len() > 1);
    let mut session = |expected: usize| {
        let mut stream = authenticate(accept(), config.clone(), registrar.enrolled).unwrap();
        send(&mut stream, &serde_json::to_vec(&manifest).unwrap());
        let (root, index): (Hash, usize) = serde_json::from_slice(&receive(&mut stream)).unwrap();
        assert_eq!((root, index), (manifest.root, expected));
        stream
    };
    let mut first = session(0);
    send(&mut first, &body[..PART]);
    drop(first); // No acknowledgment of the first part.
    let mut resumed = session(1);
    for chunk in body[PART..].chunks(PART) {
        send(&mut resumed, chunk);
    }
    resumed
}

pub(super) fn download(addr: SocketAddr) -> (Client, Vec<u8>) {
    let mut pipe = std::io::stdin().lock();
    let root = roots(receive(&mut pipe).into());
    let ticket = receive(&mut pipe);
    let key = KeyPair::generate().unwrap();
    let csr = CertificateParams::default()
        .serialize_request(&key)
        .unwrap();
    let mut bootstrap = connect(addr, client_config(&root, None));
    send(&mut bootstrap, &ticket);
    send(&mut bootstrap, csr.der());
    let id = client_config(&root, Some((receive(&mut bootstrap), &key)));
    drop(bootstrap);

    let mut first = connect(addr, id.clone());
    let raw = receive(&mut first);
    let manifest: Manifest = serde_json::from_slice(&raw).unwrap();
    let receive_part = |db: &Connection, stream: &mut Client, i: usize| {
        let bytes = receive(stream);
        manifest.check(i, &bytes).unwrap();
        db.execute(
            "INSERT INTO parts VALUES(?,?,?)",
            params![manifest.root, i, bytes],
        )
        .unwrap();
    };
    send(
        &mut first,
        &serde_json::to_vec(&(manifest.root, 0)).unwrap(),
    );
    receive_part(&store("download.sqlite"), &mut first, 0);
    drop(first);
    let mut resumed = connect(addr, id);
    assert_eq!(receive(&mut resumed), raw);
    let db = store("download.sqlite");
    let next = manifest.prefix(&db).unwrap().len().div_ceil(PART);
    send(
        &mut resumed,
        &serde_json::to_vec(&(manifest.root, next)).unwrap(),
    );
    for i in next..manifest.parts.len() {
        receive_part(&db, &mut resumed, i);
    }
    let body = manifest.prefix(&db).unwrap();
    assert_eq!((body.len(), hash(&body)), (manifest.bytes, manifest.root));
    (resumed, body)
}

// One synthetic attempt. Authority time is supplied by the test, never by the worker.
pub(super) fn grant(hub: &Connection) {
    hub.execute_batch(
        "CREATE TABLE lease(epoch INTEGER, seq INTEGER, expires INTEGER, hard_end INTEGER);
        INSERT INTO lease VALUES(2,0,30,55);",
    )
    .unwrap();
}

pub(super) fn renew(hub: &mut Connection, epoch: u32, seq: u32, now: u32) -> Result<u32> {
    let tx = hub
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    if seq == 0 || !can_dispatch(&tx, TARGET, epoch) {
        return Err("fenced");
    }
    tx.execute(
        "UPDATE lease SET seq=?,expires=min(?+30,hard_end)
                WHERE epoch=? AND seq+1=? AND expires>?",
        params![seq, now, epoch, seq, now],
    )
    .unwrap();
    let expires = tx
        .query_row(
            "SELECT expires FROM lease WHERE epoch=? AND seq=? AND expires>?",
            params![epoch, seq, now],
            |row| row.get(0),
        )
        .map_err(|_| "stale lease")?;
    tx.commit().unwrap();
    Ok(expires)
}

#[test]
fn enrollment_consumes_a_ticket_only_for_a_valid_request() {
    let mut registrar = Registrar {
        ca: ca("worker CA"),
        ticket: Some(hash(b"fixture")),
        enrolled: None,
    };
    let csr = CertificateParams::default()
        .serialize_request(&KeyPair::generate().unwrap())
        .unwrap();
    assert_eq!(
        registrar.issue(b"other", csr.der()),
        Err("invalid enrollment")
    );
    assert_eq!(registrar.issue(b"fixture", b"invalid"), Err("invalid CSR"));
    assert_eq!(registrar.enrolled, None);
    let cert = registrar.issue(b"fixture", csr.der()).unwrap();
    assert_eq!(registrar.enrolled, Some(hash(&cert)));
    assert_eq!(
        registrar.issue(b"fixture", csr.der()),
        Err("invalid enrollment")
    );
}

#[test]
fn require_both_certificate_validation_and_live_enrollment() {
    let authority = ca("server CA");
    let workers = ca("worker CA");
    let config = server_config(&authority, Some(&workers));
    let root = roots(authority.der().clone());
    let leaf_key = KeyPair::generate().unwrap();
    let mut p = CertificateParams::default();
    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    let leaf = p.signed_by(&leaf_key, &workers).unwrap();
    let valid = client_config(&root, Some((leaf.der().to_vec(), &leaf_key)));
    let active = Some(hash(leaf.der()));
    let check = |client, enrolled| {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let peer = std::thread::spawn(move || {
            let mut ch = connect(addr, client);
            ch.read_exact(&mut [0; 6]).is_ok()
        });
        let (tcp, _) = listener.accept().unwrap();
        let outcome = authenticate(tcp, config.clone(), enrolled).map(|mut s| send(&mut s, b"ok"));
        assert_eq!(peer.join().unwrap(), outcome.is_ok());
        outcome
    };
    assert_eq!(check(valid.clone(), active), Ok(()));
    assert_eq!(
        check(client_config(&root, None), active),
        Err("TLS rejected")
    );
    assert_eq!(check(valid.clone(), None), Err("inactive identity"));
    assert_eq!(
        check(valid, Some(hash(b"different worker"))),
        Err("inactive identity")
    );
    let wrong_roots = roots(ca("other server CA").der().clone());
    let wrong = client_config(&wrong_roots, Some((leaf.der().to_vec(), &leaf_key)));
    assert_eq!(check(wrong, active), Err("TLS rejected"));
}

#[test]
fn renewal_is_ordered_capped_and_cannot_resurrect_an_expired_lease() {
    let mut hub = Connection::open_in_memory().unwrap();
    freeze(&hub, b"snapshot");
    promote(&hub, TARGET, b"snapshot", Recovery::RepeatLookup).unwrap();
    grant(&hub);
    assert_eq!(renew(&mut hub, 1, 1, 5), Err("fenced"));
    assert_eq!(renew(&mut hub, 2, 2, 8), Err("stale lease"));
    assert_eq!(renew(&mut hub, 2, 1, 10), Ok(40));
    assert_eq!(renew(&mut hub, 2, 1, 18), Ok(40));
    assert_eq!(renew(&mut hub, 2, 2, 33), Ok(55));
    assert_eq!(renew(&mut hub, 2, 1, 34), Err("stale lease"));
    assert_eq!(renew(&mut hub, 2, 3, 55), Err("stale lease"));
    assert_eq!(renew(&mut hub, 2, 2, 56), Err("stale lease"));
}

#[test]
fn only_verified_contiguous_parts_count_on_reconnect() {
    let db = store(":memory:");
    let body = vec![42u8; PART + 1];
    let manifest = Manifest::new(&body);
    assert!(manifest.check(0, &body[..PART - 1]).is_err());
    assert!(manifest.check(2, &[42]).is_err());
    db.execute(
        "INSERT INTO parts VALUES(?,1,?)",
        params![manifest.root, &body[PART..]],
    )
    .unwrap();
    assert_eq!(manifest.prefix(&db), Err("gap"));
    db.execute(
        "INSERT INTO parts VALUES(?,0,?)",
        params![manifest.root, vec![1u8; PART]],
    )
    .unwrap();
    assert_eq!(manifest.prefix(&db), Err("invalid part"));
    db.execute("UPDATE parts SET body=? WHERE i=0", [&body[..PART]])
        .unwrap();
    assert_eq!(manifest.prefix(&db).unwrap(), body);
    assert!(Manifest::new(b"changed").prefix(&db).unwrap().is_empty());
}
