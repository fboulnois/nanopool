use std::{
    io::{self, Read, Write},
    pin::Pin,
    task::{Context, Poll, Waker},
};

use tokio::io::{AsyncRead, AsyncWrite, BufReader, ReadBuf};

/// Adapts an async stream to the blocking `Read` and `Write` traits that TLS
/// libraries use, returning `WouldBlock` instead of blocking
///
/// Reads are buffered, so the small reads of a TLS library become fewer reads
/// of the inner stream.
pub(crate) struct SyncStream<S> {
    inner: BufReader<S>,
    waker: Waker,
}

impl<S: AsyncRead> SyncStream<S> {
    pub(crate) fn new(inner: S) -> Self {
        Self {
            inner: BufReader::new(inner),
            waker: Waker::noop().clone(),
        }
    }
}

impl<S> SyncStream<S> {
    /// Sets the waker to notify when a blocked operation can make progress
    pub(crate) fn set_waker(&mut self, cx: &Context<'_>) {
        self.waker.clone_from(cx.waker());
    }

    pub(crate) fn get_mut(&mut self) -> &mut BufReader<S> {
        &mut self.inner
    }
}

impl<S: Unpin> SyncStream<S> {
    /// Polls the inner stream with the stored waker, mapping `Pending` to `WouldBlock`
    fn poll_inner<T>(
        &mut self,
        poll: impl FnOnce(Pin<&mut BufReader<S>>, &mut Context<'_>) -> Poll<io::Result<T>>,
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

impl<S: AsyncRead + AsyncWrite + Unpin> Write for SyncStream<S> {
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

    /// A stream that counts how often it is read
    struct CountingReader<S> {
        inner: S,
        reads: usize,
    }

    impl<S: AsyncRead + Unpin> AsyncRead for CountingReader<S> {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            self.reads += 1;
            Pin::new(&mut self.inner).poll_read(cx, buf)
        }
    }

    #[tokio::test]
    async fn test_reads_are_buffered() {
        let (inner, mut peer) = tokio::io::duplex(128);
        peer.write_all(&[7; 100]).await.unwrap();
        let mut stream = SyncStream::new(CountingReader { inner, reads: 0 });
        let mut byte = [0; 1];
        for _ in 0..100 {
            assert_eq!(stream.read(&mut byte).unwrap(), 1);
        }
        assert_eq!(stream.get_mut().get_ref().reads, 1);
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
