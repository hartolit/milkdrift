use std::{
    collections::BTreeMap,
    process::Child,
    sync::{Arc, Mutex, atomic::AtomicBool},
    thread,
    time::{Duration, Instant},
};

use milkdrift_capability::InvocationId;

pub(super) struct ProcessControl {
    pub(super) cancel_requested: AtomicBool,
    #[cfg(unix)]
    process_group: rustix::process::Pid,
}

impl ProcessControl {
    pub(super) fn new(_child: &Child) -> Self {
        Self {
            cancel_requested: AtomicBool::new(false),
            #[cfg(unix)]
            process_group: rustix::process::Pid::from_child(_child),
        }
    }

    #[cfg(unix)]
    pub(super) fn request_graceful(&self) -> Result<(), String> {
        signal_group(self.process_group, rustix::process::Signal::TERM)
    }

    #[cfg(unix)]
    pub(super) fn request_force(&self) -> Result<(), String> {
        signal_group(self.process_group, rustix::process::Signal::KILL)
    }
}

pub(super) fn owned_descendants_absent(_control: &ProcessControl) -> bool {
    #[cfg(unix)]
    {
        match rustix::process::test_kill_process_group(_control.process_group) {
            Ok(()) => false,
            Err(error) => error == rustix::io::Errno::SRCH,
        }
    }
    #[cfg(not(unix))]
    {
        // Only the immediate child is owned here. Callers must still observe its exit.
        true
    }
}

#[cfg(unix)]
fn signal_group(
    group: rustix::process::Pid,
    signal: rustix::process::Signal,
) -> Result<(), String> {
    match rustix::process::kill_process_group(group, signal) {
        Ok(()) => Ok(()),
        Err(error) if error == rustix::io::Errno::SRCH => Ok(()),
        Err(error) => Err(format!("process-group signal failed: {error}")),
    }
}

pub(super) struct ActiveRegistration {
    active: Arc<Mutex<BTreeMap<InvocationId, Arc<ProcessControl>>>>,
    invocation: InvocationId,
}

impl ActiveRegistration {
    pub(super) fn insert(
        active: Arc<Mutex<BTreeMap<InvocationId, Arc<ProcessControl>>>>,
        invocation: InvocationId,
        control: Arc<ProcessControl>,
    ) -> Result<Self, String> {
        let mut owners = active
            .lock()
            .map_err(|_error| "process ownership state is unavailable".to_owned())?;
        match owners.entry(invocation.clone()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(control);
            }
            std::collections::btree_map::Entry::Occupied(_) => {
                return Err("invocation already owns a live local process".to_owned());
            }
        }
        drop(owners);
        Ok(Self { active, invocation })
    }
}

impl Drop for ActiveRegistration {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&self.invocation);
        }
    }
}

pub(super) fn terminate_child_until(
    child: &mut Child,
    control: &ProcessControl,
    deadline: Instant,
) -> Result<(), String> {
    // Attempt both routes even when one fails. Preserve their errors unless later
    // observation proves the immediate child and its owned group have stopped.
    #[cfg(unix)]
    let force = control.request_force();
    let kill = child.kill();
    loop {
        let wait = child.try_wait();
        if matches!(&wait, Ok(Some(_))) && owned_descendants_absent(control) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            #[cfg(unix)]
            let group = force
                .as_ref()
                .map_or_else(Clone::clone, |()| "requested".to_owned());
            #[cfg(not(unix))]
            let group = "not applicable";
            return Err(format!(
                "owned process termination unconfirmed at cleanup deadline; group signal: {group}; child kill: {}; wait: {}",
                kill.as_ref().map_or_else(
                    |error| format!("{:?}", error.kind()),
                    |()| "requested".to_owned()
                ),
                wait.map_or_else(
                    |error| format!("{:?}", error.kind()),
                    |status| if status.is_some() {
                        "parent exited"
                    } else {
                        "parent running"
                    }
                    .to_owned()
                ),
            ));
        }
        thread::sleep(Duration::from_millis(5));
    }
}
