//! Watch parent directories so saving by rename never detaches a source.
use crate::{LoadedProject, NodeRegistry, graph::load_project, lockfile::lockfile_path_for};
use notify::{Event, EventKind, RecursiveMode, Watcher};
use std::{
  collections::BTreeSet,
  path::{Path, PathBuf},
  sync::{Arc, mpsc},
  time::Duration,
};
use tokio::sync::watch;

enum Message {
  Change(notify::Result<Event>),
  Stop,
}

pub struct ProjectWatch {
  send: mpsc::Sender<Message>,
  pub revisions: watch::Receiver<u64>,
}

impl Drop for ProjectWatch {
  fn drop(&mut self) {
    let _ = self.send.send(Message::Stop);
  }
}

fn project_paths(project: &LoadedProject) -> BTreeSet<PathBuf> {
  let mut paths = BTreeSet::from([project.manifest_path.clone()]);
  for pipe in project.pipelines.values() {
    paths.insert(pipe.path.clone());
    paths.insert(lockfile_path_for(pipe));
    for node in pipe.nodes.values() {
      if let Some(file) = &node.resolved_file {
        paths.insert(file.clone());
      }
      paths.extend(node.resolved_files.iter().cloned());
    }
  }
  paths
}

fn update_directories(
  watcher: &mut impl Watcher,
  watching: &mut BTreeSet<PathBuf>,
  paths: &BTreeSet<PathBuf>,
) -> notify::Result<()> {
  let wanted: BTreeSet<_> = paths.iter().filter_map(|p| p.parent().map(Path::to_owned)).collect();
  for dir in wanted.difference(watching) {
    watcher.watch(dir, RecursiveMode::NonRecursive)?;
  }
  for dir in watching.difference(&wanted) {
    let _ = watcher.unwatch(dir);
  }
  *watching = wanted;
  Ok(())
}

impl ProjectWatch {
  pub fn start(manifest: PathBuf, registry: Arc<NodeRegistry>, store: &Path) -> Self {
    let (send, receive) = mpsc::channel();
    let (signal, revisions) = watch::channel(0);
    let events = store.canonicalize().unwrap_or_else(|_| store.to_owned()).join("events.jsonl");
    let changes = send.clone();
    std::thread::spawn(move || {
      let mut watcher = match notify::recommended_watcher(move |event: notify::Result<Event>| {
        if !matches!(&event, Ok(e) if matches!(e.kind, EventKind::Access(_))) {
          let _ = changes.send(Message::Change(event));
        }
      }) {
        Ok(watcher) => watcher,
        Err(e) => {
          eprintln!("Cannot watch Artflow files: {e}");
          return;
        }
      };
      let mut watching = BTreeSet::new();
      let mut paths = BTreeSet::new();
      let mut refresh = true;
      let mut retry = false;
      loop {
        if refresh {
          // Keep the last good set on partial saves or missing files. Retry
          // discovery until a newly referenced directory becomes available.
          let project = load_project(&manifest, &registry);
          retry = project.is_err();
          if let Ok(project) = project {
            paths = project_paths(&project);
          }
          paths.insert(manifest.clone());
          paths.insert(events.clone());
          if let Err(e) = update_directories(&mut watcher, &mut watching, &paths) {
            eprintln!("Cannot subscribe to Artflow source directory: {e}");
            retry = true;
          }
          signal.send_modify(|revision| *revision += 1);
          refresh = false;
        }

        let message = if retry {
          match receive.recv_timeout(Duration::from_secs(1)) {
            Ok(message) => message,
            Err(mpsc::RecvTimeoutError::Timeout) => {
              refresh = true;
              continue;
            }
            Err(_) => break,
          }
        } else if let Ok(message) = receive.recv() {
          message
        } else {
          break;
        };
        let mut log_changed = false;
        let mut next = Some(message);
        while let Some(message) = next {
          match message {
            Message::Stop => return,
            Message::Change(Err(_)) => {
              refresh = true;
              log_changed = true;
            }
            Message::Change(Ok(event)) => {
              for path in event.paths {
                if path == events {
                  log_changed = true;
                } else if paths.contains(&path) {
                  refresh = true;
                }
              }
            }
          }
          // Coalesce the remove/create/rename burst from an atomic save.
          next = if refresh {
            receive.recv_timeout(Duration::from_millis(95)).ok()
          } else {
            receive.try_recv().ok()
          };
        }
        if log_changed && !refresh {
          signal.send_modify(|_| {});
        }
      }
    });
    Self { send, revisions }
  }
}
