//! The kernel's log from a cursor to its head, and then live, for whoever
//! follows it: each device's stream ([`http`](crate::http)), the index
//! ([`needs_you`](crate::needs_you)) and the services' feed
//! ([`services`](crate::services)).
//!
//! The cursor is its user's, who alone knows how far it has dealt with what
//! came, and passes it to each [`Follow::next`].

use std::pin::Pin;
use std::sync::Arc;

use mitzo_client_events::{After, Filter, LoggedEvent};
use mitzo_client_transport::wire::{ReadParams, ReadResult};
use tokio::sync::broadcast::{self, error::RecvError};

use crate::kernel::{Kernel, Live, ReadError};

/// The most events one read asks for.
pub(crate) const READ_PAGE: u64 = 500;

/// What came next.
#[derive(Debug)]
pub(crate) enum Next {
    /// A read's answer. Go on from its `next`: a filtered page can be empty
    /// below the head, and its `next` is past every event the kernel looked
    /// at. It reached the head if [`Follow::reading`] is now false.
    Page(ReadResult),
    /// Live events: every one, without the filter, and perhaps some that a
    /// read already gave.
    Live(Arc<Vec<LoggedEvent>>),
    /// Live events may have been missed, or may be there again after a failed
    /// read: the log is read next, from the cursor.
    Behind,
    /// The read failed or was refused. It is made again once the live feed
    /// says anything, or after [`Follow::again`].
    Failed(ReadError),
    /// The live feed has ended.
    Closed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Reading,
    Failed,
    Live,
}

type Read = Pin<Box<dyn Future<Output = Result<ReadResult, ReadError>> + Send>>;

/// One user's way through the log.
pub(crate) struct Follow {
    kernel: Kernel,
    filter: Option<Filter>,
    /// Where a read whose task fails is reported.
    stage: &'static str,
    live: broadcast::Receiver<Live>,
    place: Place,
    /// The read that has not answered. It is kept here, so that a wait that
    /// is dropped loses nothing.
    read: Option<Read>,
}

impl Follow {
    /// Subscribes to the live feed before anything is read, so that nothing
    /// falls between. `filter` is for the reads.
    pub(crate) fn new(kernel: &Kernel, filter: Option<Filter>, stage: &'static str) -> Self {
        Follow {
            kernel: kernel.clone(),
            filter,
            stage,
            live: kernel.live(),
            place: Place::Reading,
            read: None,
        }
    }

    /// Whether it is on its way to the head.
    pub(crate) fn reading(&self) -> bool {
        self.place == Place::Reading
    }

    /// Whether the last read failed, and no other is made yet.
    pub(crate) fn failed(&self) -> bool {
        self.place == Place::Failed
    }

    /// Reads the log next, from the cursor.
    pub(crate) fn again(&mut self) {
        self.place = Place::Reading;
    }

    /// Waits for what comes after `after`. It can be dropped at any time, as
    /// in a `select!`: the next call, with the same cursor, goes on with the
    /// same read.
    pub(crate) async fn next(&mut self, after: After) -> Next {
        if !self.reading() {
            return match self.live.recv().await {
                Ok(Live::Events(events)) if !self.failed() => Next::Live(events),
                Ok(_) | Err(RecvError::Lagged(_)) => {
                    self.again();
                    Next::Behind
                }
                Err(RecvError::Closed) => Next::Closed,
            };
        }
        let read = self.read.get_or_insert_with(|| {
            let (kernel, stage) = (self.kernel.clone(), self.stage);
            let params = ReadParams {
                after,
                filter: self.filter.clone(),
                limit: Some(READ_PAGE),
            };
            Box::pin(async move { kernel.ask(stage, move |k| k.read(&params)).await })
        });
        let answer = read.await;
        self.read = None;
        match answer {
            Ok(page) => {
                // A page that moves nowhere ends it too.
                if page.next == page.head || After::from(page.next) == after {
                    self.place = Place::Live;
                }
                Next::Page(page)
            }
            Err(e) => {
                self.place = Place::Failed;
                Next::Failed(e)
            }
        }
    }
}
