//! One background thread that unpacks image pixels, so a large image never holds up
//! reading a session's output or drawing a window.

use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, OnceLock};

use perilune_term::ImageData;

struct Job {
    image: Arc<ImageData>,
    done: Box<dyn FnOnce() + Send>,
}

/// Unpacks `image` on the worker, then runs `done`. Should the worker be unavailable,
/// the work happens here instead.
pub fn unpack(image: Arc<ImageData>, done: impl FnOnce() + Send + 'static) {
    let job = Job {
        image,
        done: Box::new(done),
    };
    if let Err(mpsc::SendError(job)) = worker().send(job) {
        job.image.unpack();
        (job.done)();
    }
}

fn worker() -> &'static Sender<Job> {
    static WORKER: OnceLock<Sender<Job>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (sender, jobs) = mpsc::channel::<Job>();
        let spawned = std::thread::Builder::new()
            .name("perilune-images".into())
            .spawn(move || {
                for job in jobs {
                    job.image.unpack();
                    (job.done)();
                }
            });
        if let Err(err) = spawned {
            eprintln!("perilune: images will unpack on the reading thread: {err}");
        }
        sender
    })
}
