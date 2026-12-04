
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::task::Poll;

use zeron_proto::links::resolve::{
    self as resolver, Candidate, Ctx, HostMeta, NameHit, Resolution, Searched,
};
use zeron_proto::links::Doc;
use zeron_proto::{
    SearchWorkspaceFilesRequest, WarmWorkspaceSearchRequest, WarmWorkspaceSearchResult,
    WorkspaceEntryKind, WorkspaceFileSearchMatch, WorkspaceSearchIndexState, WorkspaceTarget,
};
use zeron_rpc::methods;

use crate::client::Client;
use crate::error::ClientError;
use crate::files::{FileError, PathKind, PathMeta};

const SEARCH_LIMIT: u16 = 200;

type Search<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<WorkspaceFileSearchMatch>, ClientError>> + Send + 'a>>;

impl Client {
    pub async fn resolve_links(
        &self,
        chat_id: &str,
        candidates: &[Candidate],
        agent_cmds: &[String],
    ) -> Result<Vec<(String, Resolution)>, FileError> {
        let (device, cwd) = self.chat_files_host(chat_id)?;
        let ctx = Ctx {
            root: cwd.map(|folder| folder.trim().to_owned()).filter(|f| !f.is_empty()),
            base_dir: None,
            doc: Doc::Chat,
            agent_cmds: agent_cmds.to_vec(),
            remote: false,
        };
        let failure: Mutex<Option<FileError>> = Mutex::new(None);
        let failed = &failure;
        let answered = resolver::resolve(
            &ctx,
            candidates,
            |paths: Vec<String>| async move {
                match self.paths_metadata(chat_id, &paths).await {
                    Ok(found) => Ok(found.into_iter().map(|m| m.map(host_meta)).collect()),
                    Err(error) => {
                        let said = error.to_string();
                        *failed.lock().unwrap() = Some(error);
                        Err(said)
                    }
                }
            },
            |names: Vec<String>| self.search_names(&device, chat_id, names),
        )
        .await;
        match answered {
            Ok(answers) => Ok(answers),
            Err(said) => Err(failure.into_inner().unwrap().unwrap_or(FileError::Other(said))),
        }
    }

    async fn search_names(&self, device: &str, chat_id: &str, names: Vec<String>) -> Searched {
        let target = WorkspaceTarget {
            chat_id: Some(chat_id.to_owned()),
            space_id: None,
            checkout_path: None,
        };
        let warming = WarmWorkspaceSearchRequest { target: target.clone() };
        let mut warm = Box::pin(self.host_call::<WarmWorkspaceSearchResult>(
            device,
            methods::WARM_WORKSPACE_SEARCH,
            &warming,
        ));
        let mut searches: Vec<Search<'_>> = names
            .iter()
            .map(|name| {
                let request = SearchWorkspaceFilesRequest {
                    target: target.clone(),
                    query: name.clone(),
                    include_ignored: false,
                    limit: Some(SEARCH_LIMIT),
                };
                Box::pin(async move {
                    self.host_call(device, methods::SEARCH_WORKSPACE_FILES, &request).await
                }) as Search<'_>
            })
            .collect();
        let mut building: Option<bool> = None;
        let mut found: Vec<Option<Result<Vec<WorkspaceFileSearchMatch>, ClientError>>> =
            names.iter().map(|_| None).collect();
        std::future::poll_fn(|cx| {
            if building.is_none()
                && let Poll::Ready(reply) = warm.as_mut().poll(cx)
            {
                building = Some(
                    reply.is_ok_and(|r| r.state == WorkspaceSearchIndexState::Building),
                );
            }
            if building == Some(true) {
                return Poll::Ready(());
            }
            let mut all = building.is_some();
            for (search, slot) in searches.iter_mut().zip(found.iter_mut()) {
                if slot.is_none() {
                    match search.as_mut().poll(cx) {
                        Poll::Ready(reply) => *slot = Some(reply),
                        Poll::Pending => all = false,
                    }
                }
            }
            if all { Poll::Ready(()) } else { Poll::Pending }
        })
        .await;
        if building == Some(true) {
            return Searched { building: true, hits: vec![Vec::new(); names.len()] };
        }
        let hits = found
            .into_iter()
            .map(|reply| {
                let Some(Ok(matches)) = reply else { return Vec::new() };
                matches
                    .into_iter()
                    .filter_map(|m| {
                        let kind = match m.kind {
                            WorkspaceEntryKind::File => "file",
                            WorkspaceEntryKind::Directory => "dir",
                            WorkspaceEntryKind::Symlink => return None,
                        };
                        Some(NameHit { path: m.path, kind })
                    })
                    .collect()
            })
            .collect();
        Searched { building: false, hits }
    }
}

fn host_meta(meta: PathMeta) -> HostMeta {
    HostMeta {
        kind: match meta.kind {
            PathKind::File => "file",
            PathKind::Directory => "dir",
            PathKind::Other => "other",
        },
        size: meta.size,
        mime: None,
    }
}
