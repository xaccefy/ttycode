//! Notices when files change on disk: in the folders that are open, but for what git ignores and
//! the settings leave out, and in folders named one by one.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::workbench::globs::Globs;

/// More folders than this are not watched.
const MOST: usize = 30_000;

/// Changes are told together once nothing happened for this long, or after `PATIENCE`.
const QUIET: Duration = Duration::from_millis(80);
const PATIENCE: Duration = Duration::from_millis(600);

enum Order {
    /// Watch only these from now on: whole trees, and single folders.
    Watch(Vec<PathBuf>, Vec<PathBuf>, Arc<Globs>),
    Folder(PathBuf),
    End,
}

pub struct Watcher {
    orders: Sender<Order>,
    /// Wakes the thread, which waits for the system.
    wake: Arc<Mutex<Option<i32>>>,
}

impl Watcher {
    /// Starts to watch; `each` gets the paths that changed, on another thread.
    pub fn new(each: impl Fn(Vec<PathBuf>) + Send + 'static) -> Watcher {
        let (orders, inbox) = channel();
        let wake = Arc::new(Mutex::new(None));
        let own = wake.clone();
        let _ = std::thread::Builder::new().name("watch".into()).stack_size(512 << 10).spawn(move || system::run(&inbox, &own, &each));
        Watcher { orders, wake }
    }

    fn order(&self, order: Order) {
        let _ = self.orders.send(order);
        if let Ok(wake) = self.wake.lock()
            && let Some(fd) = *wake
        {
            // SAFETY: writes a byte to a descriptor that is open as long as it is in there.
            unsafe { libc::write(fd, b"x".as_ptr().cast(), 1) };
        }
    }

    pub fn watch(&self, trees: Vec<PathBuf>, folders: Vec<PathBuf>, leave_out: Globs) {
        self.order(Order::Watch(trees, folders, Arc::new(leave_out)));
    }

    /// Watches one more folder, without what is below it.
    pub fn add(&self, folder: &Path) {
        self.order(Order::Folder(folder.to_path_buf()));
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.order(Order::End);
    }
}

/// The folders of a tree that are worth watching.
fn walk(tree: &Path, leave_out: &Globs, most: usize, mut each: impl FnMut(&Path) -> bool) {
    let (root, leave_out) = (tree.to_path_buf(), leave_out.clone());
    let walker = ignore::WalkBuilder::new(tree)
        .hidden(false)
        .parents(true)
        .filter_entry(move |entry| {
            let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
            is_dir && entry.file_name() != ".git" && !entry.path().strip_prefix(&root).is_ok_and(|rest| leave_out.matches(rest, |_| false) || leave_out.matches(&rest.join("x"), |_| false))
        })
        .build();
    for entry in walker.flatten().take(most) {
        if !each(entry.path()) {
            return;
        }
    }
    // Of git only what tells that something was committed, staged or checked out.
    let git = tree.join(".git");
    if git.is_dir() {
        for folder in ["", "refs", "refs/heads", "refs/remotes"] {
            each(&git.join(folder));
        }
    }
}

#[cfg(target_os = "linux")]
mod system {
    use super::*;
    use std::collections::{BTreeSet, HashMap};
    use std::ffi::{CString, OsStr};
    use std::os::unix::ffi::OsStrExt;
    use std::time::Instant;

    struct Inotify {
        fd: i32,
        folders: HashMap<i32, PathBuf>,
        known: HashMap<PathBuf, i32>,
    }

    impl Inotify {
        fn add(&mut self, folder: &Path) -> bool {
            if self.known.contains_key(folder) {
                return true;
            }
            let Ok(path) = CString::new(folder.as_os_str().as_bytes()) else { return true };
            let mask = libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_FROM | libc::IN_MOVED_TO | libc::IN_CLOSE_WRITE | libc::IN_MODIFY | libc::IN_DELETE_SELF | libc::IN_ONLYDIR | libc::IN_EXCL_UNLINK;
            // SAFETY: the descriptor is open and the path ends with a zero.
            let watch = unsafe { libc::inotify_add_watch(self.fd, path.as_ptr(), mask) };
            if watch < 0 {
                // Out of watches: what is watched already has to do. Anything else is about this folder only.
                return std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOSPC);
            }
            self.folders.insert(watch, folder.to_path_buf());
            self.known.insert(folder.to_path_buf(), watch);
            true
        }

        fn clear(&mut self) {
            for (watch, _) in self.folders.drain() {
                // SAFETY: the watch was made on this descriptor.
                unsafe { libc::inotify_rm_watch(self.fd, watch) };
            }
            self.known.clear();
        }

        /// Reads what happened. Folders that are new are watched from now on.
        fn read(&mut self, trees: &[PathBuf], leave_out: &Globs, changed: &mut BTreeSet<PathBuf>) {
            #[repr(align(8))]
            struct Buffer([u8; 16 << 10]);
            let mut buffer = Buffer([0; 16 << 10]);
            loop {
                // SAFETY: reads into the buffer, no more than it holds.
                let count = unsafe { libc::read(self.fd, buffer.0.as_mut_ptr().cast(), buffer.0.len()) };
                if count <= 0 {
                    return;
                }
                let mut at = 0;
                let size = std::mem::size_of::<libc::inotify_event>();
                while at + size <= count as usize {
                    // SAFETY: the system wrote whole events; reading it byte by byte needs no alignment.
                    let event: libc::inotify_event = unsafe { std::ptr::read_unaligned(buffer.0[at..].as_ptr().cast()) };
                    let name = &buffer.0[at + size..(at + size + event.len as usize).min(count as usize)];
                    let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
                    at += size + event.len as usize;
                    if event.mask & libc::IN_Q_OVERFLOW != 0 {
                        // Too much happened to say what: everything may have changed.
                        changed.extend(trees.iter().cloned());
                        continue;
                    }
                    let Some(folder) = self.folders.get(&event.wd).cloned() else { continue };
                    if event.mask & (libc::IN_IGNORED | libc::IN_DELETE_SELF) != 0 {
                        self.folders.remove(&event.wd);
                        self.known.remove(&folder);
                        continue;
                    }
                    if name.ends_with(b".lock") && folder.ends_with(".git") {
                        continue;
                    }
                    let path = folder.join(OsStr::from_bytes(name));
                    let created = event.mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0;
                    if created && event.mask & libc::IN_ISDIR != 0 && trees.iter().any(|t| path.starts_with(t)) && !folder.components().any(|c| c.as_os_str() == ".git") {
                        walk(&path, leave_out, 2000, |folder| self.add(folder));
                    }
                    changed.insert(path);
                }
            }
        }
    }

    pub fn run(inbox: &Receiver<Order>, wake: &Mutex<Option<i32>>, each: &(impl Fn(Vec<PathBuf>) + Send)) {
        let mut pipe = [0i32; 2];
        // SAFETY: both calls only make descriptors, which this thread closes when it ends.
        let fd = unsafe {
            if libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) < 0 {
                return;
            }
            libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK)
        };
        if let Ok(mut wake) = wake.lock() {
            *wake = Some(pipe[1]);
        }
        let mut inotify = Inotify { fd, folders: HashMap::new(), known: HashMap::new() };
        let mut trees: Vec<PathBuf> = Vec::new();
        let mut leave_out = Arc::new(Globs::default());
        let mut changed: BTreeSet<PathBuf> = BTreeSet::new();
        let mut since: Option<Instant> = None;
        'run: loop {
            while let Ok(order) = inbox.try_recv() {
                match order {
                    Order::End => break 'run,
                    Order::Folder(folder) => {
                        inotify.add(&folder);
                    }
                    Order::Watch(new, folders, out) => {
                        inotify.clear();
                        (trees, leave_out) = (new, out);
                        folders.iter().for_each(|f| {
                            inotify.add(f);
                        });
                        for tree in &trees {
                            let left = MOST.saturating_sub(inotify.known.len());
                            walk(tree, &leave_out, left, |folder| inotify.add(folder));
                        }
                    }
                }
            }
            let timeout = match since {
                None => -1,
                Some(begun) => QUIET.min(PATIENCE.saturating_sub(begun.elapsed())).as_millis() as i32,
            };
            let mut waits = [libc::pollfd { fd, events: libc::POLLIN, revents: 0 }, libc::pollfd { fd: pipe[0], events: libc::POLLIN, revents: 0 }];
            // SAFETY: both descriptors are open, and the list has two entries.
            let ready = unsafe { libc::poll(waits.as_mut_ptr(), 2, timeout) };
            if waits[1].revents != 0 {
                let mut bytes = [0u8; 64];
                // SAFETY: reads into the buffer, no more than it holds.
                while unsafe { libc::read(pipe[0], bytes.as_mut_ptr().cast(), bytes.len()) } > 0 {}
            }
            if waits[0].revents != 0 {
                inotify.read(&trees, &leave_out, &mut changed);
                if !changed.is_empty() {
                    since.get_or_insert_with(Instant::now);
                }
            }
            if ready == 0 || since.is_some_and(|b| b.elapsed() >= PATIENCE) {
                since = None;
                if !changed.is_empty() {
                    each(std::mem::take(&mut changed).into_iter().collect());
                }
            }
        }
        if let Ok(mut wake) = wake.lock() {
            *wake = None;
        }
        // SAFETY: nothing uses them any more.
        unsafe {
            libc::close(fd);
            libc::close(pipe[0]);
            libc::close(pipe[1]);
        }
    }
}

/// Elsewhere folders are looked at now and then.
#[cfg(not(target_os = "linux"))]
mod system {
    use super::*;
    use std::collections::HashMap;
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::SystemTime;

    type Seen = HashMap<PathBuf, SystemTime>;

    fn look(folder: &Path, seen: &mut Seen) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if let Ok(modified) = entry.metadata().and_then(|m| m.modified()) {
                seen.insert(entry.path(), modified);
            }
        }
    }

    pub fn run(inbox: &Receiver<Order>, _: &Mutex<Option<i32>>, each: &(impl Fn(Vec<PathBuf>) + Send)) {
        let mut folders: Vec<PathBuf> = Vec::new();
        let mut before: Option<Seen> = None;
        loop {
            match inbox.recv_timeout(Duration::from_secs(2)) {
                Ok(Order::End) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(Order::Folder(folder)) => folders.push(folder),
                Ok(Order::Watch(trees, single, out)) => {
                    folders = single;
                    for tree in &trees {
                        walk(tree, &out, 3000, |folder| {
                            folders.push(folder.to_path_buf());
                            true
                        });
                    }
                    before = None;
                }
                Err(RecvTimeoutError::Timeout) => {
                    let mut now = Seen::new();
                    folders.iter().for_each(|f| look(f, &mut now));
                    if let Some(before) = &before {
                        let mut changed: Vec<PathBuf> = now.iter().filter(|(p, m)| before.get(*p) != Some(m)).map(|(p, _)| p.clone()).collect();
                        changed.extend(before.keys().filter(|p| !now.contains_key(*p)).cloned());
                        if !changed.is_empty() {
                            each(changed);
                        }
                    }
                    before = Some(now);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_told_but_for_what_is_ignored() {
        let root = std::env::temp_dir().join(format!("ttycode-watch-{}", std::process::id()));
        for folder in ["src", "target/deep", "node_modules/x", ".git/objects"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        std::fs::write(root.join(".gitignore"), "target\n").unwrap();
        let (tell, told) = channel();
        let watcher = Watcher::new(move |paths| {
            let _ = tell.send(paths);
        });
        let out = Globs::new([&serde_json::json!({"**/node_modules/*/**": true})]);
        watcher.watch(vec![root.clone()], Vec::new(), out);
        std::thread::sleep(Duration::from_millis(300));
        for file in ["src/a.rs", "target/deep/b", "node_modules/x/c", ".git/objects/d", ".git/index"] {
            std::fs::write(root.join(file), "x").unwrap();
        }
        // A folder made meanwhile is watched, too.
        std::fs::create_dir(root.join("new")).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        std::fs::write(root.join("new/e"), "x").unwrap();
        let mut all: Vec<String> = Vec::new();
        while let Ok(paths) = told.recv_timeout(Duration::from_millis(3000)) {
            all.extend(paths.iter().map(|p| p.strip_prefix(&root).unwrap().display().to_string()));
            if all.iter().any(|p| p == "new/e") {
                break;
            }
        }
        all.sort();
        all.dedup();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(all, [".git/index", "new", "new/e", "src/a.rs"]);
    }
}
