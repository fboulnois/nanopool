use std::{
    io::{self, Read, Write},
    pin::Pin,
    task::{Context, Poll, Waker},
};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// Adapts an async stream to the blocking `Read` and `Write` traits that TLS
/// libraries use, returning `WouldBlock` instead of blocking
pub(crate) struct SyncStream<S> {
    inner: S,
    waker: Waker,
}

impl<S> SyncStream<S> {
    pub(crate) fn new(inner: S) -> Self {
        Self {
            inner,
            waker: Waker::noop().clone(),
        }
    }

    /// Sets the waker to notify when a blocked operation can make progress
    pub(crate) fn set_waker(&mut self, cx: &Context<'_>) {
        self.waker.clone_from(cx.waker());
    }

    pub(crate) fn get_mut(&mut self) -> &mut S {
        &mut self.inner
    }
}

impl<S: Unpin> SyncStream<S> {
    /// Polls the inner stream with the stored waker, mapping `Pending` to `WouldBlock`
    fn poll_inner<T>(
        &mut self,
        poll: impl FnOnce(Pin<&mut S>, &mut Context<'_>) -> Poll<io::Result<T>>,
    ) -> io::Result<T> {
        let mut cx = Context::from_waker(&self.waker);
        match poll(Pin::new(&mut self.inner), &mut cx) {
            Poll::Ready(result) => result,
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
}

impl<S: AsyncRead + Unpin> Read for SyncStream<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut buf = ReadBuf::new(buf);
        self.poll_inner(|inner, cx| inner.poll_read(cx, &mut buf))?;
        Ok(buf.filled().len())
    }
}

impl<S: AsyncWrite + Unpin> Write for SyncStream<S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.poll_inner(|inner, cx| inner.poll_write(cx, buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.poll_inner(AsyncWrite::poll_flush)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        task::Wake,
    };

    use tokio::io::AsyncWriteExt;

    /// A waker that counts how often it is woken
    struct CountingWaker(AtomicUsize);

    impl Wake for CountingWaker {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn test_read_would_block_until_data() {
        let (inner, mut peer) = tokio::io::duplex(8);
        let mut stream = SyncStream::new(inner);
        let mut buf = [0; 4];
        let error = stream.read(&mut buf).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        peer.write_all(b"data").await.unwrap();
        assert_eq!(stream.read(&mut buf).unwrap(), 4);
        assert_eq!(&buf, b"data");
    }

    #[tokio::test]
    async fn test_write_would_block_when_full() {
        let (inner, _peer) = tokio::io::duplex(8);
        let mut stream = SyncStream::new(inner);
        assert_eq!(stream.write(b"12345678").unwrap(), 8);
        let error = stream.write(b"9").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    }

    #[tokio::test]
    async fn test_waker_is_woken() {
        let (inner, mut peer) = tokio::io::duplex(8);
        let mut stream = SyncStream::new(inner);
        let counter = Arc::new(CountingWaker(AtomicUsize::new(0)));
        let waker = Waker::from(counter.clone());
        stream.set_waker(&Context::from_waker(&waker));
        let error = stream.read(&mut [0; 4]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        peer.write_all(b"data").await.unwrap();
        assert_eq!(counter.0.load(Ordering::SeqCst), 1);
    }
}
