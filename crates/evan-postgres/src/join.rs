//! Helpers that run several futures at the same time in one test task
//!
//! The tests do not depend on an executor directly. These helpers poll
//! several futures in turn on the task of the test. Each future waits for the
//! database, so their statements reach the database in an interleaved order.

use std::future::poll_fn;
use std::pin::Pin;
use std::task::Poll;

/// A future that a test runs beside other futures
pub(crate) type TestFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// Runs several futures at the same time and returns their outputs in order
///
/// Each poll of the joined future polls each future that is not ready. The
/// output at an index is the output of the future at the same index.
pub(crate) async fn join_all<T>(futures: Vec<TestFuture<'_, T>>) -> Vec<T> {
    let mut futures: Vec<Option<TestFuture<'_, T>>> = futures.into_iter().map(Some).collect();
    let mut outputs: Vec<Option<T>> = futures.iter().map(|_| None).collect();

    poll_fn(|context| {
        for (slot, output) in futures.iter_mut().zip(outputs.iter_mut()) {
            let Some(future) = slot else {
                continue;
            };

            if let Poll::Ready(value) = future.as_mut().poll(context) {
                *output = Some(value);
                *slot = None;
            }
        }

        if futures.iter().all(Option::is_none) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;

    outputs.into_iter().flatten().collect()
}

/// Runs two futures of different types at the same time
///
/// The joined future is ready when both futures are ready.
pub(crate) async fn join<A, B>(first: A, second: B) -> (A::Output, B::Output)
where
    A: Future,
    B: Future,
{
    let mut first = Box::pin(first);
    let mut second = Box::pin(second);
    let mut first_output = None;
    let mut second_output = None;

    poll_fn(|context| {
        if first_output.is_none()
            && let Poll::Ready(value) = first.as_mut().poll(context)
        {
            first_output = Some(value);
        }

        if second_output.is_none()
            && let Poll::Ready(value) = second.as_mut().poll(context)
        {
            second_output = Some(value);
        }

        match (first_output.take(), second_output.take()) {
            (Some(first), Some(second)) => Poll::Ready((first, second)),
            (first, second) => {
                first_output = first;
                second_output = second;
                Poll::Pending
            }
        }
    })
    .await
}
