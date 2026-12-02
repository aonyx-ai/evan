//! A minimal executor for the tests of the log in memory

use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::thread;

/// Runs a future to its end on the current thread
///
/// The functions of the log in memory do not wait, so their futures finish on
/// the first poll. If a future does wait, this function polls it again after
/// it gives the processor to another thread.
pub(super) fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());

    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => return output,
            Poll::Pending => thread::yield_now(),
        }
    }
}
