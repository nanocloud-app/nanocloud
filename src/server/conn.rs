//! Accepting and serving connections, with the timeouts that stop slow or
//! stalled clients from holding connections open forever.
//!
//! axum's `serve` cannot configure hyper, so connections are served here
//! with hyper's HTTP/1 builder and two limits:
//!
//! - **Header read timeout** ([`Timeouts::header_read`]): a request's
//!   headers must arrive within it, so a "slowloris" client that trickles
//!   them in byte by byte is cut off. hyper starts this timer as soon as
//!   it waits for a request, so it also closes keep-alive connections that
//!   send no further request.
//! - **Idle timeout** ([`Timeouts::idle`]): a connection on which no byte
//!   has moved in either direction for this long is closed, e.g. an upload
//!   whose body stopped arriving, or a client that stopped reading a
//!   download. Slow transfers that keep
//!   moving are never cut off: there is deliberately no overall request
//!   timeout. (A paused video player whose connection was closed asks again
//!   with a `Range` request on resume.)

use std::{
    future::Future,
    io,
    net::SocketAddr,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, Request},
};
use hyper::body::Incoming;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    time::{Instant, Sleep},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tower::ServiceExt;

/// Connection time limits; see the module documentation.
#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    pub header_read: Duration,
    pub idle: Duration,
}

impl Timeouts {
    pub const DEFAULT: Self = Self {
        // hyper's own default; browsers send headers in one go.
        header_read: Duration::from_secs(30),
        // Long enough for any request that is still working (a big delete,
        // a slow disk), short enough to free the connections of clients
        // that went away without closing them.
        idle: Duration::from_secs(120),
    };
}

/// Serves `app` on `listener` until `shutdown` is cancelled.
///
/// Then no new connections are accepted, every open connection is asked to
/// finish its current request and close, and this returns once all of them
/// are closed. (The caller limits how long that may take.)
pub async fn serve(
    listener: TcpListener,
    app: Router,
    timeouts: Timeouts,
    shutdown: CancellationToken,
) {
    let connections = TaskTracker::new();
    loop {
        let accepted = tokio::select! {
            () = shutdown.cancelled() => break,
            accepted = listener.accept() => accepted,
        };
        match accepted {
            Ok((stream, peer)) => {
                connections.spawn(serve_connection(
                    stream,
                    peer,
                    app.clone(),
                    timeouts,
                    shutdown.clone(),
                ));
            }
            // The client gave up before it was accepted: nothing to do.
            Err(err) if is_connection_error(&err) => {}
            // Usually out of file descriptors. Retrying at once would spin;
            // connections that close meanwhile free some up.
            Err(err) => {
                tracing::warn!("cannot accept connections: {err}");
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    () = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
            }
        }
    }
    // Closing the listener refuses new connections while the open ones finish.
    drop(listener);
    connections.close();
    connections.wait().await;
}

/// Serves the requests of one connection until either side closes it.
async fn serve_connection(
    stream: TcpStream,
    peer: SocketAddr,
    app: Router,
    timeouts: Timeouts,
    shutdown: CancellationToken,
) {
    // Handlers find the client address in `ConnectInfo`, as with axum's
    // `serve` (client IP for the login throttle, the trusted-proxy check).
    let service = app.map_request(move |mut request: Request<Incoming>| {
        request.extensions_mut().insert(ConnectInfo(peer));
        request.map(Body::new)
    });
    let io = TokioIo::new(IdleTimeout::new(stream, timeouts.idle));
    let connection = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(timeouts.header_read)
        .serve_connection(io, TowerToHyperService::new(service));
    tokio::pin!(connection);

    let result = tokio::select! {
        result = connection.as_mut() => result,
        () = shutdown.cancelled() => {
            // Finish the request in progress (if any), then close.
            connection.as_mut().graceful_shutdown();
            connection.await
        }
    };
    // Timeouts and clients that hang up are routine, not worth a warning.
    if let Err(err) = result {
        tracing::debug!("connection from {peer} ended: {err}");
    }
}

/// Accept errors caused by the client, not by this server.
fn is_connection_error(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
    )
}

/// A connection that fails with [`io::ErrorKind::TimedOut`] once no byte
/// has moved in either direction for `timeout`.
///
/// Only pending reads and writes look at the clock: as long as data flows,
/// nothing is checked.
struct IdleTimeout<T> {
    inner: T,
    timeout: Duration,
    last_activity: Instant,
    /// Wakes the connection to check. It is moved forward only when it
    /// fires, so a busy connection costs no timer updates.
    timer: Pin<Box<Sleep>>,
}

impl<T> IdleTimeout<T> {
    fn new(inner: T, timeout: Duration) -> Self {
        let now = Instant::now();
        Self {
            inner,
            timeout,
            last_activity: now,
            timer: Box::pin(tokio::time::sleep_until(now + timeout)),
        }
    }

    fn record_activity(&mut self) {
        self.last_activity = Instant::now();
    }

    /// Called when a read or write is pending: an error once the connection
    /// has been idle too long, otherwise `Ok` with the timer armed to wake
    /// the connection for the next check.
    fn check_idle(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        while self.timer.as_mut().poll(cx).is_ready() {
            let deadline = self.last_activity + self.timeout;
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("no data for {} seconds", self.timeout.as_secs()),
                ));
            }
            // There was activity since the timer was set: wait for the rest.
            // The new deadline is in the future, so the next poll is pending
            // (and registers the wake-up).
            self.timer.as_mut().reset(deadline);
        }
        Ok(())
    }

    /// Passes a ready result on, or checks for idleness while pending.
    fn track<R>(&mut self, poll: Poll<io::Result<R>>, cx: &mut Context<'_>) -> Poll<io::Result<R>> {
        match poll {
            Poll::Ready(result) => Poll::Ready(result),
            Poll::Pending => match self.check_idle(cx) {
                Ok(()) => Poll::Pending,
                Err(err) => Poll::Ready(Err(err)),
            },
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for IdleTimeout<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let before = buf.filled().len();
        let poll = Pin::new(&mut this.inner).poll_read(cx, buf);
        if buf.filled().len() > before {
            this.record_activity();
        }
        this.track(poll, cx)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for IdleTimeout<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let poll = Pin::new(&mut this.inner).poll_write(cx, buf);
        if matches!(poll, Poll::Ready(Ok(written)) if written > 0) {
            this.record_activity();
        }
        this.track(poll, cx)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let poll = Pin::new(&mut this.inner).poll_write_vectored(cx, bufs);
        if matches!(poll, Poll::Ready(Ok(written)) if written > 0) {
            this.record_activity();
        }
        this.track(poll, cx)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let poll = Pin::new(&mut this.inner).poll_flush(cx);
        this.track(poll, cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let poll = Pin::new(&mut this.inner).poll_shutdown(cx);
        this.track(poll, cx)
    }
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Bytes,
        routing::{get, post},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    const SHORT: Timeouts = Timeouts {
        header_read: Duration::from_millis(300),
        idle: Duration::from_millis(300),
    };
    /// Generous upper bound for "the server closed the connection".
    const CLOSED_WITHIN: Duration = Duration::from_secs(3);
    const BIG_RESPONSE: usize = 64 * 1024 * 1024;

    fn app() -> Router {
        Router::new()
            .route("/", get(|| async { "ok" }))
            .route(
                "/count",
                post(|body: Bytes| async move { body.len().to_string() }),
            )
            .route(
                "/big",
                get(|| async {
                    // Produced lazily, so the server blocks on a full socket.
                    let chunk = Bytes::from(vec![b'x'; 64 * 1024]);
                    let chunks = BIG_RESPONSE / chunk.len();
                    let stream = futures_util::stream::iter(
                        std::iter::repeat_n(chunk, chunks).map(Ok::<_, io::Error>),
                    );
                    Body::from_stream(stream)
                }),
            )
            .route(
                "/peer",
                get(|ConnectInfo(peer): ConnectInfo<SocketAddr>| async move { peer.to_string() }),
            )
    }

    async fn start() -> (SocketAddr, CancellationToken, tokio::task::JoinHandle<()>) {
        start_with(SHORT).await
    }

    async fn start_with(
        timeouts: Timeouts,
    ) -> (SocketAddr, CancellationToken, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let shutdown = CancellationToken::new();
        let server = tokio::spawn(serve(listener, app(), timeouts, shutdown.clone()));
        (addr, shutdown, server)
    }

    /// Reads until the server closes the connection; `None` if it did not
    /// within [`CLOSED_WITHIN`].
    async fn read_until_closed(stream: &mut TcpStream) -> Option<Vec<u8>> {
        let mut received = Vec::new();
        let read = tokio::time::timeout(CLOSED_WITHIN, async {
            let mut buf = vec![0; 64 * 1024];
            loop {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => received.extend_from_slice(&buf[..n]),
                }
            }
        });
        read.await.ok().map(|()| received)
    }

    /// Reads one response whose body is `body`.
    async fn read_response(stream: &mut TcpStream, body: &str) -> String {
        let mut response = Vec::new();
        let mut buf = [0; 1024];
        while !response.ends_with(body.as_bytes()) {
            let n = stream.read(&mut buf).await.unwrap();
            assert!(
                n > 0,
                "closed early: {}",
                String::from_utf8_lossy(&response)
            );
            response.extend_from_slice(&buf[..n]);
        }
        String::from_utf8(response).unwrap()
    }

    #[tokio::test]
    async fn requests_are_served_with_the_peer_address() {
        let (addr, _shutdown, _server) = start().await;
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let local = stream.local_addr().unwrap().to_string();
        stream
            .write_all(b"GET /peer HTTP/1.1\r\nHost: x\r\n\r\n")
            .await
            .unwrap();
        let response = read_response(&mut stream, &local).await;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    }

    #[tokio::test]
    async fn request_headers_sent_too_slowly_are_cut_off() {
        // A byte every 100 ms never trips the idle timeout: this is hyper's
        // header timer at work.
        let (addr, _shutdown, _server) = start_with(Timeouts {
            header_read: Duration::from_millis(300),
            idle: Duration::from_secs(60),
        })
        .await;
        let mut stream = TcpStream::connect(addr).await.unwrap();
        // The headers never end: "X-Slow: GET / HTTP/1.1\r\nHost: x\r\n...".
        let mut trickle = b"GET / HTTP/1.1\r\nHost: x\r\nX-Slow: ".iter().cycle();
        let started = Instant::now();
        // Writes start failing once the server has closed the connection.
        while stream.write_all(&[*trickle.next().unwrap()]).await.is_ok() {
            assert!(started.elapsed() < CLOSED_WITHIN, "not cut off");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    #[tokio::test]
    async fn idle_keep_alive_connections_are_closed() {
        // By hyper's header timer: the idle timeout is far off.
        let (addr, _shutdown, _server) = start_with(Timeouts {
            header_read: Duration::from_millis(300),
            idle: Duration::from_secs(60),
        })
        .await;
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
            .await
            .unwrap();
        read_response(&mut stream, "ok").await;
        assert_eq!(read_until_closed(&mut stream).await, Some(Vec::new()));
    }

    #[tokio::test]
    async fn a_stalled_upload_body_is_cut_off() {
        let (addr, _shutdown, _server) = start().await;
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"POST /count HTTP/1.1\r\nHost: x\r\nContent-Length: 100\r\n\r\n0123456789")
            .await
            .unwrap();
        let received = read_until_closed(&mut stream).await.expect("closed");
        assert!(!received.starts_with(b"HTTP/1.1 200"));
    }

    #[tokio::test]
    async fn a_slow_but_steady_upload_is_not_cut_off() {
        let (addr, _shutdown, _server) = start().await;
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"POST /count HTTP/1.1\r\nHost: x\r\nContent-Length: 10\r\n\r\n")
            .await
            .unwrap();
        // 1 s in total, more than three idle timeouts, but never 300 ms quiet.
        for byte in b"0123456789" {
            tokio::time::sleep(Duration::from_millis(100)).await;
            stream.write_all(&[*byte]).await.unwrap();
        }
        let response = read_response(&mut stream, "\r\n\r\n10").await;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    }

    #[tokio::test]
    async fn a_client_that_stops_reading_is_disconnected() {
        let (addr, _shutdown, _server) = start().await;
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"GET /big HTTP/1.1\r\nHost: x\r\n\r\n")
            .await
            .unwrap();
        // The socket buffers fill up and the server's writes stall.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let received = read_until_closed(&mut stream).await.expect("closed");
        assert!(received.starts_with(b"HTTP/1.1 200"));
        assert!(received.len() < BIG_RESPONSE, "the whole response arrived");
    }

    #[tokio::test]
    async fn shutdown_closes_idle_connections_and_returns() {
        let (addr, shutdown, server) = start().await;
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
            .await
            .unwrap();
        read_response(&mut stream, "ok").await;

        shutdown.cancel();
        tokio::time::timeout(Duration::from_millis(200), server)
            .await
            .expect("serve returned")
            .unwrap();
        assert_eq!(read_until_closed(&mut stream).await, Some(Vec::new()));
    }
}
