//! For testing the writing on a real model without waiting on pictures: text goes to one
//! backend (the real generator), everything else (pictures, videos, sounds) to another
//! (the instant mock). `--fake-media`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use futures_util::future::BoxFuture;
use yarner_engine::backend::{
    Backend, BackendError, Job, JobId, JobKind, ModelCaps, Priority, QueueEntry, Submitted,
};

pub struct Split {
    pub text: Arc<dyn Backend>,
    pub media: Arc<dyn Backend>,
    /// Jobs the media backend has.
    fake: Mutex<HashSet<JobId>>,
}

impl Split {
    pub fn new(text: Arc<dyn Backend>, media: Arc<dyn Backend>) -> Arc<Self> {
        Arc::new(Self {
            text,
            media,
            fake: Mutex::default(),
        })
    }

    fn of(&self, id: &JobId) -> &Arc<dyn Backend> {
        if self.fake.lock().unwrap().contains(id) {
            &self.media
        } else {
            &self.text
        }
    }
}

impl Backend for Split {
    fn submit(
        &self,
        job: Job,
        priority: Priority,
        preempt: bool,
    ) -> BoxFuture<'_, Result<Submitted, BackendError>> {
        Box::pin(async move {
            if job.kind() == JobKind::Text {
                return self.text.submit(job, priority, preempt).await;
            }
            let s = self.media.submit(job, priority, preempt).await?;
            // Prefixed: the two backends' ids could meet.
            let id = format!("fake-{}", s.id);
            self.fake.lock().unwrap().insert(id.clone());
            Ok(Submitted { id, ..s })
        })
    }

    fn reprioritize(&self, id: &JobId, priority: Priority) -> BoxFuture<'_, ()> {
        let (b, id) = self.route(id);
        Box::pin(async move { b.reprioritize(&id, priority).await })
    }

    fn cancel(&self, id: &JobId) -> BoxFuture<'_, ()> {
        let (b, id) = self.route(id);
        Box::pin(async move { b.cancel(&id).await })
    }

    fn queue(&self) -> BoxFuture<'_, Vec<QueueEntry>> {
        Box::pin(async move {
            let mut q = self.text.queue().await;
            q.extend(self.media.queue().await.into_iter().map(|mut e| {
                e.id = format!("fake-{}", e.id);
                e
            }));
            q
        })
    }

    fn create_session(&self, model: &str) -> BoxFuture<'_, Option<String>> {
        self.text.create_session(model)
    }

    fn drop_session(&self, session: &str) -> BoxFuture<'_, ()> {
        self.text.drop_session(session)
    }

    fn started(&self, id: &JobId) -> bool {
        let (b, id) = self.route(id);
        b.started(&id)
    }

    fn queued(&self, id: &JobId) -> Option<u32> {
        let (b, id) = self.route(id);
        b.queued(&id)
    }

    fn loading(&self, id: &JobId) -> bool {
        let (b, id) = self.route(id);
        b.loading(&id)
    }

    fn progress(&self, id: &JobId) -> Option<f32> {
        let (b, id) = self.route(id);
        b.progress(&id)
    }

    /// The real generator's models: the story is written for what it runs.
    fn models(&self) -> BoxFuture<'_, Vec<ModelCaps>> {
        self.text.models()
    }
}

impl Split {
    /// The backend a job is on, and its id there.
    fn route(&self, id: &JobId) -> (Arc<dyn Backend>, JobId) {
        let b = self.of(id).clone();
        let inner = id.strip_prefix("fake-").map(str::to_string);
        match inner {
            Some(i) if Arc::ptr_eq(&b, &self.media) => (b, i),
            _ => (b, id.clone()),
        }
    }
}
