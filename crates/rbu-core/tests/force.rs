use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rbu_core::ports::{
    DeleteMode, DirEntryInfo, FileRemover, FileSystem, RegistryError, RegistryKey, RegistryReader,
    RegistryValue, RegistryWriter, RemoveError, RemoveOutcome,
};
use rbu_core::runner::{
    LockingProcess, ProcessControl, ProcessLauncher, ProcessOutcome, QueueControl, QueueEvent,
    QueueItemStatus, RunnerError, RunningProcess,
};
use rbu_core::{
    AppEntry, AppSource, ForceDeps, ForceOptions, ForceQueue, HookConfig, RealFileSystem,
    RealFileWriter, RegistryHive, RegistryView, SystemPaths,
};

#[derive(Clone, Copy)]
enum LaunchBehavior {
    Block,
    Exit(i32),
}

struct FakeLauncher {
    behaviors: Mutex<VecDeque<LaunchBehavior>>,
    launched: Mutex<Vec<String>>,
    terminated: Arc<AtomicUsize>,
}

impl FakeLauncher {
    fn new(behaviors: impl IntoIterator<Item = LaunchBehavior>) -> Arc<Self> {
        Arc::new(Self {
            behaviors: Mutex::new(behaviors.into_iter().collect()),
            launched: Mutex::new(Vec::new()),
            terminated: Arc::new(AtomicUsize::new(0)),
        })
    }

    fn launched(&self) -> Vec<String> {
        self.launched.lock().unwrap().clone()
    }
}

struct FakeProcess {
    behavior: LaunchBehavior,
    done: bool,
    terminated: Arc<AtomicUsize>,
}

impl ProcessLauncher for FakeLauncher {
    fn launch(
        &self,
        command: &rbu_core::CommandSpec,
    ) -> Result<Box<dyn RunningProcess>, RunnerError> {
        self.launched
            .lock()
            .unwrap()
            .push(command.command_line().to_string());
        let behavior = self
            .behaviors
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(LaunchBehavior::Exit(0));
        Ok(Box::new(FakeProcess {
            behavior,
            done: false,
            terminated: self.terminated.clone(),
        }))
    }
}

impl RunningProcess for FakeProcess {
    fn id(&self) -> u32 {
        7
    }

    fn wait(&mut self, timeout: Duration) -> Result<ProcessOutcome, RunnerError> {
        if self.done {
            return Ok(ProcessOutcome::Exited(0));
        }
        match self.behavior {
            LaunchBehavior::Exit(code) => {
                self.done = true;
                Ok(ProcessOutcome::Exited(code))
            }
            LaunchBehavior::Block => {
                let started = Instant::now();
                while !self.done && started.elapsed() < timeout {
                    std::thread::sleep(Duration::from_millis(5));
                }
                if self.done {
                    Ok(ProcessOutcome::Exited(0))
                } else {
                    Ok(ProcessOutcome::TimedOut)
                }
            }
        }
    }

    fn terminate(&mut self) -> Result<(), RunnerError> {
        if !self.done {
            self.done = true;
            self.terminated.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }
}

struct FakeControl {
    processes: Vec<LockingProcess>,
    abort_on_kill: Arc<Mutex<Option<Sender<QueueControl>>>>,
    killed: Mutex<Vec<u32>>,
}

impl FakeControl {
    fn empty() -> Arc<Self> {
        Arc::new(Self {
            processes: Vec::new(),
            abort_on_kill: Arc::new(Mutex::new(None)),
            killed: Mutex::new(Vec::new()),
        })
    }

    fn with_process(pid: u32) -> Arc<Self> {
        Arc::new(Self {
            processes: vec![LockingProcess {
                pid,
                name: "locked.exe".into(),
            }],
            abort_on_kill: Arc::new(Mutex::new(None)),
            killed: Mutex::new(Vec::new()),
        })
    }

    fn abort_on_kill(&self, control: Sender<QueueControl>) {
        *self.abort_on_kill.lock().unwrap() = Some(control);
    }
}

impl ProcessControl for FakeControl {
    fn find_locking(&self, _path: &Path) -> Result<Vec<LockingProcess>, RunnerError> {
        Ok(self.processes.clone())
    }

    fn terminate(&self, pid: u32) -> Result<(), RunnerError> {
        self.killed.lock().unwrap().push(pid);
        if let Some(control) = self.abort_on_kill.lock().unwrap().take() {
            let _ = control.send(QueueControl::Abort);
        }
        Ok(())
    }
}

struct FakeRegistry {
    keys: HashSet<RegistryKey>,
}

impl FakeRegistry {
    fn new(key: RegistryKey) -> Arc<Self> {
        Arc::new(Self {
            keys: HashSet::from([key]),
        })
    }
}

impl RegistryReader for FakeRegistry {
    fn subkeys(&self, key: &RegistryKey) -> Result<Vec<String>, RegistryError> {
        if self.keys.contains(key) {
            Ok(Vec::new())
        } else {
            Err(RegistryError::new(2, "key not found"))
        }
    }

    fn values(&self, _key: &RegistryKey) -> Result<Vec<RegistryValue>, RegistryError> {
        Ok(Vec::new())
    }
}

struct FakeRegistryWriter {
    deleted: Mutex<Vec<RegistryKey>>,
}

impl FakeRegistryWriter {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            deleted: Mutex::new(Vec::new()),
        })
    }

    fn deleted(&self) -> Vec<RegistryKey> {
        self.deleted.lock().unwrap().clone()
    }
}

impl RegistryWriter for FakeRegistryWriter {
    fn delete_tree(&self, key: &RegistryKey) -> Result<(), RegistryError> {
        self.deleted.lock().unwrap().push(key.clone());
        Ok(())
    }
}

struct FakeRemover {
    calls: Mutex<Vec<(PathBuf, DeleteMode)>>,
}

impl FakeRemover {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> Vec<(PathBuf, DeleteMode)> {
        self.calls.lock().unwrap().clone()
    }
}

impl FileRemover for FakeRemover {
    fn remove(&self, path: &Path, mode: DeleteMode) -> Result<RemoveOutcome, RemoveError> {
        self.calls.lock().unwrap().push((path.to_path_buf(), mode));
        Ok(RemoveOutcome::Recycled)
    }
}

fn force_app(root: &Path, id: &str) -> AppEntry {
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("app.exe"), b"MZ").unwrap();
    let mut app = AppEntry::new(id, id, AppSource::Registry);
    app.install_location = Some(dir);
    app.registry_key = Some(RegistryKey::new(
        RegistryHive::Hkcu,
        RegistryView::Native64,
        format!(r"Software\ForceTest\{id}"),
    ));
    app
}

fn force_deps(
    root: &Path,
    launcher: Arc<dyn ProcessLauncher>,
    control: Arc<dyn ProcessControl>,
    registry: Arc<dyn RegistryReader>,
    writer: Arc<dyn RegistryWriter>,
    remover: Arc<dyn FileRemover>,
) -> ForceDeps {
    force_deps_with_fs(
        root,
        launcher,
        control,
        registry,
        writer,
        remover,
        Arc::new(RealFileSystem),
    )
}

fn force_deps_with_fs(
    root: &Path,
    launcher: Arc<dyn ProcessLauncher>,
    control: Arc<dyn ProcessControl>,
    registry: Arc<dyn RegistryReader>,
    writer: Arc<dyn RegistryWriter>,
    remover: Arc<dyn FileRemover>,
    fs: Arc<dyn FileSystem>,
) -> ForceDeps {
    ForceDeps {
        launcher,
        process_control: control,
        registry,
        registry_writer: writer,
        fs,
        remover,
        writer: Arc::new(RealFileWriter),
        startup: None,
        paths: SystemPaths::for_test(root),
    }
}

struct AliasedFileSystem {
    alias: PathBuf,
    canonical: PathBuf,
}

impl AliasedFileSystem {
    fn resolve(&self, path: &Path) -> PathBuf {
        path.strip_prefix(&self.alias)
            .map_or_else(|_| path.to_path_buf(), |rest| self.canonical.join(rest))
    }
}

impl FileSystem for AliasedFileSystem {
    fn read_dir(&self, path: &Path) -> std::io::Result<Vec<DirEntryInfo>> {
        RealFileSystem.read_dir(&self.resolve(path))
    }

    fn read_to_string(&self, path: &Path) -> std::io::Result<String> {
        RealFileSystem.read_to_string(&self.resolve(path))
    }

    fn read_prefix(&self, path: &Path, limit: usize) -> std::io::Result<Vec<u8>> {
        RealFileSystem.read_prefix(&self.resolve(path), limit)
    }

    fn exists(&self, path: &Path) -> bool {
        RealFileSystem.exists(&self.resolve(path))
    }

    fn is_dir(&self, path: &Path) -> bool {
        RealFileSystem.is_dir(&self.resolve(path))
    }

    fn file_size(&self, path: &Path) -> Option<u64> {
        RealFileSystem.file_size(&self.resolve(path))
    }

    fn is_reparse_point(&self, path: &Path) -> bool {
        RealFileSystem.is_reparse_point(&self.resolve(path))
    }

    fn canonicalize(&self, path: &Path) -> std::io::Result<PathBuf> {
        Ok(self.resolve(path))
    }
}

fn force_options(root: &Path) -> ForceOptions {
    ForceOptions {
        backup_root: Some(root.join("backups")),
        timeout: Duration::from_secs(30),
        hooks: HookConfig {
            pre_uninstall: Some("hook.exe".into()),
            post_uninstall: Some("post.exe".into()),
        },
        ..ForceOptions::default()
    }
}

#[test]
fn abort_before_force_pre_hook_skips_hook_removal_and_post_hook() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let app = force_app(root, "ContosoEditor");
    let launcher = FakeLauncher::new([LaunchBehavior::Exit(0)]);
    let remover = FakeRemover::new();
    let writer = FakeRegistryWriter::new();
    let deps = force_deps(
        root,
        launcher.clone(),
        FakeControl::empty(),
        FakeRegistry::new(app.registry_key.clone().unwrap()),
        writer.clone(),
        remover.clone(),
    );
    let (queue, events) = ForceQueue::new(vec![app], force_options(root), deps);
    events.control.send(QueueControl::Abort).unwrap();
    let summary = queue.run();
    assert!(summary.aborted, "message: {:?}", summary.results[0].message);
    assert_eq!(summary.results.len(), 1);
    assert_eq!(
        summary.results[0].status,
        QueueItemStatus::Cancelled,
        "message: {:?}",
        summary.results[0].message
    );
    assert!(launcher.launched().is_empty());
    assert!(remover.calls().is_empty());
    assert!(writer.deleted().is_empty());
}

#[test]
fn abort_during_force_pre_hook_terminates_hook_and_stops_queue() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let alpha = force_app(root, "ContosoEditor");
    let beta = force_app(root, "FabrikamViewer");
    let launcher = FakeLauncher::new([LaunchBehavior::Block, LaunchBehavior::Block]);
    let remover = FakeRemover::new();
    let writer = FakeRegistryWriter::new();
    let deps = force_deps(
        root,
        launcher.clone(),
        FakeControl::empty(),
        FakeRegistry::new(alpha.registry_key.clone().unwrap()),
        writer.clone(),
        remover.clone(),
    );
    let (queue, events) = ForceQueue::new(vec![alpha, beta], force_options(root), deps);
    let handle = std::thread::spawn(move || queue.run());
    loop {
        match events.events.recv_timeout(Duration::from_secs(5)).unwrap() {
            QueueEvent::AppStarted { app_id, .. } if app_id == "ContosoEditor" => {
                while launcher.launched().is_empty() {
                    std::thread::sleep(Duration::from_millis(2));
                }
                events.control.send(QueueControl::Abort).unwrap();
                break;
            }
            QueueEvent::AppStarted { .. } => continue,
            _ => continue,
        }
    }
    let started = Instant::now();
    let summary = handle.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(summary.aborted, "message: {:?}", summary.results[0].message);
    assert_eq!(summary.results.len(), 2);
    assert!(
        summary
            .results
            .iter()
            .all(|result| result.status == QueueItemStatus::Cancelled),
        "messages: {:?}",
        summary
            .results
            .iter()
            .map(|result| result.message.as_deref())
            .collect::<Vec<_>>()
    );
    assert_eq!(launcher.launched().len(), 1);
    assert_eq!(launcher.terminated.load(Ordering::SeqCst), 1);
    assert!(remover.calls().is_empty());
    assert!(writer.deleted().is_empty());
}

#[test]
fn terminate_hung_during_force_pre_hook_fails_cleanly_without_hanging() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let app = force_app(root, "ContosoEditor");
    let launcher = FakeLauncher::new([LaunchBehavior::Block]);
    let remover = FakeRemover::new();
    let writer = FakeRegistryWriter::new();
    let deps = force_deps(
        root,
        launcher.clone(),
        FakeControl::empty(),
        FakeRegistry::new(app.registry_key.clone().unwrap()),
        writer.clone(),
        remover.clone(),
    );
    let (queue, events) = ForceQueue::new(vec![app], force_options(root), deps);
    let handle = std::thread::spawn(move || queue.run());
    loop {
        match events.events.recv_timeout(Duration::from_secs(5)).unwrap() {
            QueueEvent::AppStarted { app_id, .. } if app_id == "ContosoEditor" => {
                while launcher.launched().is_empty() {
                    std::thread::sleep(Duration::from_millis(2));
                }
                events
                    .control
                    .send(QueueControl::TerminateHung {
                        app_id: "ContosoEditor".into(),
                    })
                    .unwrap();
                break;
            }
            _ => continue,
        }
    }
    let started = Instant::now();
    let summary = handle.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(!summary.aborted);
    assert_eq!(
        summary.results[0].status,
        QueueItemStatus::Failed,
        "message: {:?}",
        summary.results[0].message
    );
    assert!(
        summary.results[0]
            .message
            .as_deref()
            .unwrap_or_default()
            .contains("hook terminated by user"),
        "{:?}",
        summary.results[0]
    );
    assert_eq!(launcher.terminated.load(Ordering::SeqCst), 1);
    assert_eq!(launcher.launched().len(), 1, "post-hook must be skipped");
    assert!(remover.calls().is_empty());
    assert!(writer.deleted().is_empty());
}

#[test]
fn abort_midway_through_force_stages_skips_removal_and_post_hook() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let alpha = force_app(root, "ContosoEditor");
    let beta = force_app(root, "FabrikamViewer");
    let launcher = FakeLauncher::new([LaunchBehavior::Exit(0)]);
    let remover = FakeRemover::new();
    let writer = FakeRegistryWriter::new();
    let mut options = force_options(root);
    options.auto_kill_locking_processes = true;
    options.hooks = HookConfig {
        pre_uninstall: None,
        post_uninstall: Some("post.exe".into()),
    };
    let control = FakeControl::with_process(42);
    let (queue, events) = ForceQueue::new(
        vec![alpha.clone(), beta],
        options,
        force_deps(
            root,
            launcher.clone(),
            control.clone(),
            FakeRegistry::new(alpha.registry_key.clone().unwrap()),
            writer.clone(),
            remover.clone(),
        ),
    );
    control.abort_on_kill(events.control.clone());
    let handle = std::thread::spawn(move || queue.run());
    let started = Instant::now();
    let summary = handle.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(summary.aborted, "message: {:?}", summary.results[0].message);
    assert_eq!(summary.results.len(), 2);
    assert!(
        summary
            .results
            .iter()
            .all(|result| result.status == QueueItemStatus::Cancelled),
        "messages: {:?}",
        summary
            .results
            .iter()
            .map(|result| result.message.as_deref())
            .collect::<Vec<_>>()
    );
    assert_eq!(control.killed.lock().unwrap().as_slice(), &[42]);
    assert!(remover.calls().is_empty(), "file deletion must not start");
    assert!(
        writer.deleted().is_empty(),
        "registry deletion must not start"
    );
    assert!(
        launcher.launched().is_empty(),
        "the Force post-hook must be skipped after abort"
    );
}

#[test]
fn force_removal_runs_stages_backs_up_registry_and_runs_post_hook() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let app = force_app(root, "ContosoEditor");
    let key = app.registry_key.clone().unwrap();
    let launcher = FakeLauncher::new([LaunchBehavior::Exit(0), LaunchBehavior::Exit(0)]);
    let control = FakeControl::with_process(42);
    let registry = FakeRegistry::new(key.clone());
    let writer = FakeRegistryWriter::new();
    let remover = FakeRemover::new();
    let deps = force_deps(
        root,
        launcher.clone(),
        control.clone(),
        registry,
        writer.clone(),
        remover.clone(),
    );
    let mut options = force_options(root);
    options.auto_kill_locking_processes = true;
    let (queue, _events) = ForceQueue::new(vec![app.clone()], options, deps);
    let summary = queue.run();
    assert!(
        !summary.aborted,
        "message: {:?}",
        summary.results[0].message
    );
    assert_eq!(
        summary.results[0].status,
        QueueItemStatus::Succeeded,
        "message: {:?}",
        summary.results[0].message
    );
    assert_eq!(launcher.launched().len(), 2);
    assert_eq!(control.killed.lock().unwrap().as_slice(), &[42]);
    assert_eq!(remover.calls()[0].0, app.install_location.clone().unwrap());
    assert_eq!(writer.deleted(), vec![key]);
    let backup_files: Vec<PathBuf> = std::fs::read_dir(root.join("backups"))
        .unwrap()
        .flat_map(|entry| std::fs::read_dir(entry.unwrap().path()).unwrap())
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(
        backup_files
            .iter()
            .any(|path| path.extension().is_some_and(|ext| ext == "reg")),
        "missing .reg backup in {backup_files:?}"
    );
}

#[test]
fn force_removal_accepts_an_8_3_short_path_install_location() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let alias_root = root.join("RUNNER~1");
    let mut app = force_app(root, "ContosoEditor");
    app.install_location = Some(alias_root.join("ContosoEditor"));
    let key = app.registry_key.clone().unwrap();
    let launcher = FakeLauncher::new([LaunchBehavior::Exit(0), LaunchBehavior::Exit(0)]);
    let remover = FakeRemover::new();
    let writer = FakeRegistryWriter::new();
    let deps = force_deps_with_fs(
        root,
        launcher.clone(),
        FakeControl::empty(),
        FakeRegistry::new(key.clone()),
        writer.clone(),
        remover.clone(),
        Arc::new(AliasedFileSystem {
            alias: alias_root,
            canonical: root.to_path_buf(),
        }),
    );
    let (queue, _events) = ForceQueue::new(vec![app.clone()], force_options(root), deps);

    let summary = queue.run();

    assert!(
        !summary.aborted,
        "message: {:?}",
        summary.results[0].message
    );
    assert_eq!(
        summary.results[0].status,
        QueueItemStatus::Succeeded,
        "message: {:?}",
        summary.results[0].message
    );
    assert_eq!(launcher.launched().len(), 2);
    assert_eq!(remover.calls()[0].0, app.install_location.clone().unwrap());
    assert_eq!(writer.deleted(), vec![key]);
}
