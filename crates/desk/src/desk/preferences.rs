//! A project override is keyed by the full project root already confirmed
//! for this conversation. Changing pages never rewrites the global defaults.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<bool>,
}

impl Desk {
    pub(crate) fn preference_project(&self) -> Option<&str> {
        let path = match &self.page {
            Page::New => {
                let here = &self.kept.folder;
                self.kept
                    .linked
                    .as_ref()
                    .filter(|(tree, _)| tree == here)
                    .map_or(here.as_str(), |(_, project)| project.as_str())
            }
            Page::Chat(id) if snapshot::is_view(id) => return None,
            Page::Chat(_) | Page::Terminal(_) => of(self.shown_row()?),
        };
        // A remote shell identifies a machine but no local project root.
        feed::places::absolute(path).then_some(path)
    }

    pub(crate) fn preferences(&self) -> Preferences {
        self.preference_project()
            .and_then(|path| self.kept.per_project.get(path))
            .copied()
            .unwrap_or_default()
    }

    pub(crate) fn send_modified(&self) -> bool {
        self.preferences()
            .modified
            .unwrap_or(self.kept.send_with_modifier)
    }

    pub(crate) fn all_diffs(&self) -> bool {
        self.preferences().row.unwrap_or(self.kept.panel.row)
    }

    pub(crate) fn markdown_source(&self) -> bool {
        !self
            .preferences()
            .preview
            .unwrap_or(!self.kept.panel.source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_worktree_inherits_only_its_parent_project_and_an_unknown_or_remote_page_uses_global_defaults()
     {
        let mut desk = Desk::new(Kept::default());
        let project = "/site/shop";
        let tree = "/tmp/shop-cart";
        let other = "/archive/shop";
        let folder = |id: &str, project: &str, folder: &str| Row {
            chat: id.into(),
            project: project.into(),
            folder: folder.into(),
            ..Row::default()
        };
        desk.rows_came(
            vec![folder("a", project, tree), folder("b", other, other)],
            &[],
        );
        desk.kept.per_project.insert(
            project.into(),
            Preferences {
                modified: Some(true),
                row: Some(true),
                preview: Some(false),
            },
        );
        let custom = |desk: &Desk| {
            (
                desk.send_modified(),
                desk.all_diffs(),
                desk.markdown_source(),
            )
        };
        desk.go(Page::Chat("a".into()));
        assert_eq!(custom(&desk), (true, true, true));
        desk.go(Page::Chat("b".into()));
        assert_eq!(custom(&desk), (false, false, false));
        desk.go(Page::New);
        desk.kept.folder = tree.into();
        desk.kept.linked = Some((tree.into(), project.into()));
        assert_eq!(custom(&desk), (true, true, true));
        desk.go(Page::Chat("lost".into()));
        assert_eq!(custom(&desk), (false, false, false));
        desk.consoles.push(
            crate::Console::remote("remote/t1".into(), project.into(), 1)
                .unwrap()
                .0,
        );
        desk.go(Page::Terminal("remote/t1".into()));
        assert!(desk.preference_project().is_none());
        assert_eq!(custom(&desk), (false, false, false));
    }
}
