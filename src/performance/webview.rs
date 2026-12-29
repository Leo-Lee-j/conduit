//! Private working sets only. A disappearing process invalidates this sample
//! rather than making the sum look smaller than it is.
use std::collections::HashSet;
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2},
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};

#[derive(Clone, Copy)]
pub(crate) enum WebProcess {
    Browser,
    Renderer,
    Gpu,
    Other,
}

#[derive(Default)]
pub(crate) struct WebMemory {
    pub browser: usize,
    pub renderer: usize,
    pub gpu: usize,
    pub other: usize,
    pub total_with_host: usize,
}

impl WebMemory {
    pub fn sample(processes: Vec<(u32, WebProcess)>) -> Option<Self> {
        Self::collect(std::process::id(), processes, private_working_set)
    }

    fn collect(
        host: u32,
        processes: Vec<(u32, WebProcess)>,
        read: impl Fn(u32) -> Option<usize>,
    ) -> Option<Self> {
        let mut seen = HashSet::from([host]);
        let mut memory = Self {
            total_with_host: read(host)?,
            ..Self::default()
        };
        for (pid, kind) in processes {
            if !seen.insert(pid) {
                continue;
            }
            let bytes = read(pid)?;
            let group = match kind {
                WebProcess::Browser => &mut memory.browser,
                WebProcess::Renderer => &mut memory.renderer,
                WebProcess::Gpu => &mut memory.gpu,
                WebProcess::Other => &mut memory.other,
            };
            *group = group.checked_add(bytes)?;
            memory.total_with_host = memory.total_with_host.checked_add(bytes)?;
        }
        Some(memory)
    }
}

fn private_working_set(pid: u32) -> Option<usize> {
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: size,
        ..Default::default()
    };
    // SAFETY: The EX2 buffer extends the required prefix. Close the owned
    // handle after the synchronous read on both success and failure.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let ok = GetProcessMemoryInfo(handle, (&raw mut counters).cast(), size);
        CloseHandle(handle);
        (ok != 0 && counters.cb == size).then_some(counters.PrivateWorkingSetSize)
    }
}

#[cfg(test)]
mod tests {
    use super::{WebMemory, WebProcess::*};

    #[test]
    fn web_memory_counts_unique_processes_and_rejects_partial_samples() {
        let processes = vec![
            (1, Browser),
            (2, Browser),
            (3, Renderer),
            (4, Renderer),
            (3, Renderer),
            (5, Gpu),
            (6, Other),
        ];
        let memory = WebMemory::collect(1, processes.clone(), |pid| Some(pid as usize)).unwrap();
        assert_eq!(
            (memory.browser, memory.renderer, memory.gpu, memory.other),
            (2, 7, 5, 6)
        );
        assert_eq!(memory.total_with_host, 21);
        assert!(WebMemory::collect(1, processes, |pid| (pid != 5).then_some(1)).is_none());
    }
}
