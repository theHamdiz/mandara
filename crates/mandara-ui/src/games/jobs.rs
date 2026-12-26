//! One background job at a time, whatever is asked meanwhile: the newest
//! request waits and takes the place of an older one still waiting.

/// What runs, and what comes after it.
#[derive(Debug)]
pub struct Jobs<T> {
    running: bool,
    waiting: Option<T>,
}

impl<T> Default for Jobs<T> {
    fn default() -> Self {
        Self { running: false, waiting: None }
    }
}

impl<T> Jobs<T> {
    /// `job` back if it is to run now; else it waits for the one running.
    pub fn ask(&mut self, job: T) -> Option<T> {
        if self.running {
            self.waiting = Some(job);
            return None;
        }
        self.running = true;
        Some(job)
    }

    /// The job running ended: the next one to run. Its result is stale if
    /// there is one.
    pub fn done(&mut self) -> Option<T> {
        let next = self.waiting.take();
        self.running = next.is_some();
        next
    }

    pub fn busy(&self) -> bool {
        self.running
    }

    /// Nothing more follows the job running.
    pub fn forget_waiting(&mut self) {
        self.waiting = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_job_runs_and_only_the_newest_request_waits() {
        let mut jobs = Jobs::default();
        assert_eq!((jobs.busy(), jobs.ask('a')), (false, Some('a')));
        assert_eq!((jobs.ask('b'), jobs.ask('c'), jobs.busy()), (None, None, true));
        assert_eq!(jobs.done(), Some('c'), "b was overtaken and never runs");
        assert!(jobs.busy());
        assert_eq!((jobs.done(), jobs.busy()), (None, false));
        jobs.ask('d');
        jobs.ask('e');
        jobs.forget_waiting();
        assert_eq!((jobs.done(), jobs.busy()), (None, false));
    }
}
