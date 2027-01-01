//! How other PCs reach a Control Center.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt as _, Full};
use hyper::body::{Body as _, Bytes, Incoming};
use hyper::header::{
    AUTHORIZATION, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, HeaderValue,
    X_CONTENT_TYPE_OPTIONS,
};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

use crate::center::ControlCenter;
use crate::error::FleetError;
use crate::files::Lease;
use crate::gateway::{CALLS, CAPTURED_AT, Gateway, OBSERVATION, PictureNote};
use crate::refusal::{Refusal, RefusalKind};

/// How long a PC may say nothing in the middle of something.
const SILENCE: Duration = Duration::from_secs(20);
/// How long a whole request may take.
const WHOLE: Duration = Duration::from_secs(120);
/// Connections at the same time.
const MOST: usize = 128;

pub(crate) type Answer = Response<Full<Bytes>>;

/// Something that answers requests.
pub(crate) trait Handler: Send + Sync + 'static {
    fn answer(self: Arc<Self>, request: Request<Incoming>) -> impl Future<Output = Answer> + Send;
}

/// A server in the background. It ends when this is dropped.
#[derive(Debug)]
pub(crate) struct Server {
    pub(crate) address: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl Server {
    /// Answer requests that come to a port. Call it inside a tokio runtime.
    pub(crate) fn start(
        listener: std::net::TcpListener,
        tls: Option<TlsAcceptor>,
        handler: Arc<impl Handler>,
    ) -> io::Result<Self> {
        listener.set_nonblocking(true)?;
        let listener = TcpListener::from_std(listener)?;
        let address = listener.local_addr()?;
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            tokio::select! {
                () = accept(listener, tls, handler) => {}
                _ = stopped => {}
            }
        });
        Ok(Self {
            address,
            stop: Some(stop),
            task,
        })
    }

    /// End it, and wait until it has ended.
    pub(crate) async fn stop(mut self) {
        drop(self.stop.take());
        let _ = (&mut self.task).await;
    }
}

async fn accept(listener: TcpListener, tls: Option<TlsAcceptor>, handler: Arc<impl Handler>) {
    let places = Arc::new(Semaphore::new(MOST));
    // They end with this function.
    let mut connections = JoinSet::new();
    loop {
        while connections.try_join_next().is_some() {}
        let Ok((stream, _)) = listener.accept().await else {
            // Such as too many open files. It may pass.
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let Ok(place) = Arc::clone(&places).try_acquire_owned() else {
            continue;
        };
        let (tls, handler) = (tls.clone(), Arc::clone(&handler));
        connections.spawn(async move {
            connect(stream, tls, handler).await;
            drop(place);
        });
    }
}

async fn connect(stream: TcpStream, tls: Option<TlsAcceptor>, handler: Arc<impl Handler>) {
    let _ = stream.set_nodelay(true);
    match tls {
        None => talk(stream, handler).await,
        Some(tls) => {
            if let Ok(Ok(stream)) = timeout(SILENCE, tls.accept(stream)).await {
                talk(stream, handler).await;
            }
        }
    }
}

async fn talk(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    handler: Arc<impl Handler>,
) {
    let service = service_fn(move |request| {
        let handler = Arc::clone(&handler);
        async move { Ok::<_, std::convert::Infallible>(handler.answer(request).await) }
    });
    // Somebody who hangs up in the middle is no news.
    let _ = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(SILENCE)
        .serve_connection(TokioIo::new(stream), service)
        .await;
}

/// An answer that nothing keeps.
pub(crate) fn reply(status: StatusCode, kind: &'static str, body: impl Into<Bytes>) -> Answer {
    let mut answer = Response::new(Full::new(body.into()));
    *answer.status_mut() = status;
    let headers = answer.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    answer
}

pub(crate) fn reply_json(status: StatusCode, value: &Value) -> Answer {
    reply(status, "application/json; charset=utf-8", value.to_string())
}

impl Refusal {
    fn reply(&self) -> Answer {
        let (code, status) = self.kind.code();
        let mut body = json!({ "code": code, "error": self.message() });
        if let RefusalKind::Gap(last) = self.kind {
            body["committed_sequence"] = last.into();
        }
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        reply_json(status, &body)
    }
}

/// Read what a request holds.
async fn read(mut body: Incoming, headers: &HeaderMap, limit: usize) -> Result<Vec<u8>, Refusal> {
    let length = headers.get(CONTENT_LENGTH).map(HeaderValue::to_str);
    let length = length.and_then(|length| length.ok()?.parse::<usize>().ok());
    let Some(length) = length else {
        return Err(Refusal::new(
            RefusalKind::LengthRequired,
            "Content-Length is required.",
        ));
    };
    if length > limit {
        return Err(Refusal::new(
            RefusalKind::TooLarge,
            "That request is too large.",
        ));
    }
    let ended = || Refusal::new(RefusalKind::Truncated, "The request ended early.");
    let mut content = Vec::with_capacity(length);
    let all = async {
        while !body.is_end_stream() {
            let frame = timeout(SILENCE, body.frame()).await.map_err(|_| ended())?;
            match frame {
                Some(Ok(frame)) => content.extend_from_slice(frame.data_ref().map_or(&[], |x| x)),
                Some(Err(_)) => return Err(ended()),
                None => break,
            }
        }
        Ok(())
    };
    timeout(WHOLE, all).await.map_err(|_| ended())??;
    if content.len() == length {
        Ok(content)
    } else {
        Err(ended())
    }
}

/// Answers other PCs.
struct ForNodes {
    center: Arc<ControlCenter>,
    gateway: Gateway,
}

impl ForNodes {
    async fn take(self: Arc<Self>, request: Request<Incoming>) -> Result<Value, Refusal> {
        let (head, body) = request.into_parts();
        let path = head.uri.path().to_owned();
        if head.method == Method::GET && path.strip_prefix(CALLS) == Some("hello") {
            return Ok(Gateway::hello(&self.center));
        }
        if head.method != Method::POST {
            return Err(Refusal::new(RefusalKind::Unknown, "Unknown address."));
        }
        let text = |name: &str| {
            let value = head.headers.get(name).and_then(|value| value.to_str().ok());
            value.map(str::to_owned)
        };
        let authorization = text(AUTHORIZATION.as_str());
        let this = Arc::clone(&self);
        let call = blocking(move || {
            this.gateway
                .enter(&this.center, &path, authorization.as_deref())
        });
        let call = call.await?;
        let body = read(body, &head.headers, call.limit).await?;
        let picture = PictureNote {
            captured_at: text(CAPTURED_AT).and_then(|time| time.parse().ok()),
            observation_id: text(OBSERVATION).unwrap_or_default(),
        };
        blocking(move || self.gateway.answer(&self.center, &call, &picture, &body)).await
    }
}

/// The database and files make a thread wait, which the others must not notice.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Refusal> + Send + 'static,
) -> Result<T, Refusal> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(|_| io::Error::other("this request stopped in the middle"))?
}

impl Handler for ForNodes {
    async fn answer(self: Arc<Self>, request: Request<Incoming>) -> Answer {
        match self.take(request).await {
            Ok(value) => reply_json(StatusCode::OK, &value),
            Err(refusal) => refusal.reply(),
        }
    }
}

/// Lets other PCs connect to a Control Center, until it is stopped.
#[derive(Debug)]
pub struct Watching {
    server: Server,
    _lease: Lease,
}

impl Watching {
    /// Begin to listen. The Control Center remembers the port. Call it inside a tokio
    /// runtime.
    ///
    /// # Errors
    /// Another program on this PC does it already, or has the port.
    pub fn start(
        mut center: ControlCenter,
        host: IpAddr,
        port: Option<u16>,
    ) -> Result<(Self, Arc<ControlCenter>), FleetError> {
        let Some(lease) = center.lease()? else {
            return Err(FleetError::here(
                "Argus is already watching from another window on this PC.",
            ));
        };
        let port = port.unwrap_or_else(|| center.port());
        // On Windows the standard library leaves SO_REUSEADDR off. There it would let
        // another program take the port.
        let listener = std::net::TcpListener::bind((host, port)).map_err(|error| {
            FleetError::here(if error.kind() == io::ErrorKind::AddrInUse {
                format!(
                    "Port {port} on this PC is already in use. Close the other program, or pick \
                     another port with --port."
                )
            } else {
                format!("Other PCs can't connect here: {error}")
            })
        })?;
        center.set_port(listener.local_addr()?.port())?;
        let tls = center.certificate.server();
        let tls = tls.map_err(|error| FleetError::here(format!("{error}")))?;
        center
            .store
            .with_runs(|database, runs| runs.clean_up(database))?;
        let center = Arc::new(center);
        let handler = ForNodes {
            center: Arc::clone(&center),
            gateway: Gateway::default(),
        };
        let tls = Some(TlsAcceptor::from(Arc::new(tls)));
        let server = Server::start(listener, tls, Arc::new(handler))?;
        let watching = Self {
            server,
            _lease: lease,
        };
        Ok((watching, center))
    }

    /// Where it listens.
    #[must_use]
    pub fn address(&self) -> SocketAddr {
        self.server.address
    }

    /// Stop. Runs on other PCs go on, and they try again until somebody watches.
    pub async fn stop(self) {
        self.server.stop().await;
    }
}
