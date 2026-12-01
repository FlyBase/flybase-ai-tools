//! Published positive term-to-record memberships and the release's full child graph.
mod annotations;

use crate::error::{ToolError, ToolResult};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use std::{path::Path, sync::Mutex};

const TOOL: &str = "entities_for_term";
const PAGE: &str = include_str!("../../sql/sqlite/term_memberships.sql");
const TERM_EXISTS: &str = "select exists(select 1 from terms where id=?1)";

pub(crate) struct TermMemberships {
    db: Mutex<Connection>,
    annotations: bool,
}

pub(crate) struct Member {
    pub id: String,
    pub matching_terms: i64,
    pub example_term: String,
}

pub(crate) struct MembershipPage {
    pub total: i64,
    pub nodes: i64,
    pub members: Vec<Member>,
}

impl TermMemberships {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let db = super::sealed_sqlite::open(path)?;
        let metadata = |key| {
            db.query_row("select value from metadata where key=?1", [key], |r| {
                r.get::<_, String>(0)
            })
        };
        let annotations = match metadata("schema")?.as_str() {
            "term_memberships_v1" => false,
            "term_memberships_v2" => true,
            _ => anyhow::bail!("wrong term membership schema"),
        };
        if annotations {
            annotations::check_schema(&db)?;
        }
        ensure!(
            metadata("release")? == release,
            "term membership release mismatch"
        );
        db.prepare(TERM_EXISTS)?;
        db.prepare(PAGE)?;
        Ok(Self {
            db: Mutex::new(db),
            annotations,
        })
    }

    pub(crate) fn page(
        &self,
        roots: &[String],
        include: bool,
        class: &str,
        limit: i64,
        offset: i64,
    ) -> ToolResult<MembershipPage> {
        let db = self.db.lock().map_err(backend)?;
        let mut exists = db.prepare_cached(TERM_EXISTS).map_err(backend)?;
        for term in roots {
            if !exists
                .query_row([term], |r| r.get::<_, bool>(0))
                .map_err(backend)?
            {
                return Err(ToolError::NotFound {
                    tool: TOOL,
                    message: format!(
                        "{term} is absent from the published term dictionary, child graph and positive association catalog"
                    ),
                });
            }
        }
        let mut statement = db.prepare_cached(PAGE).map_err(backend)?;
        let mut rows = statement
            .query(params![
                serde_json::to_string(roots).map_err(backend)?,
                include,
                class,
                limit,
                offset
            ])
            .map_err(backend)?;
        let mut page = MembershipPage {
            total: 0,
            nodes: 0,
            members: vec![],
        };
        while let Some(row) = rows.next().map_err(backend)? {
            page.nodes = row.get(0).map_err(backend)?;
            let hits: i64 = row.get(1).map_err(backend)?;
            if page.nodes > 40_000 || hits > 200_000 {
                return Err(ToolError::LimitExceeded {tool: TOOL, message: "published membership exceeds 40,000 terms or 200,000 associations; choose narrower terms or set include_descendants=false".into()});
            }
            page.total = row.get(2).map_err(backend)?;
            if let Some(id) = row.get(3).map_err(backend)? {
                page.members.push(Member {
                    id,
                    matching_terms: row.get(4).map_err(backend)?,
                    example_term: row.get(5).map_err(backend)?,
                });
            }
        }
        Ok(page)
    }
}

fn backend(error: impl std::fmt::Debug) -> ToolError {
    tracing::error!(tool = TOOL, ?error, "published membership lookup failed");
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "published term memberships temporarily unavailable".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_and_subtree_membership_paging_counts_each_association_once() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "create table terms(id text primary key);
             create table children(parent text, child text, primary key(parent,child));
             create table members(term text,class text,id text,primary key(term,class,id));
             insert into terms values ('GO:1'),('GO:2'),('GO:3'),('GO:4');
             insert into children values ('GO:1','GO:2'),('GO:2','GO:3'),('GO:3','GO:2');
             insert into members values ('GO:1','FBgn','FBgn0000001'),
                                        ('GO:2','FBgn','FBgn0000001'),
                                        ('GO:3','FBgn','FBgn0000002'),
                                        ('GO:2','FBim','FBim0000001');",
        )
        .unwrap();
        let backend = TermMemberships {
            db: Mutex::new(db),
            annotations: false,
        };
        let one = vec!["GO:1".into()];
        let roots = vec!["GO:1".into(), "GO:2".into()];
        let first = backend.page(&roots, true, "FBgn", 1, 0).unwrap();
        assert_eq!((first.total, first.nodes, first.members.len()), (2, 3, 1));
        assert_eq!(first.members[0].id, "FBgn0000001");
        assert_eq!(first.members[0].matching_terms, 2);
        let last = backend.page(&roots, true, "FBgn", 1, 1).unwrap();
        assert_eq!(last.members[0].id, "FBgn0000002");
        assert_eq!(last.members[0].example_term, "GO:3");
        let past = backend.page(&roots, true, "FBgn", 1, 2).unwrap();
        assert_eq!((past.total, past.nodes, past.members.len()), (2, 3, 0));
        let direct = backend.page(&one, false, "FBim", 1, 0).unwrap();
        assert_eq!((direct.total, direct.nodes), (0, 1));
        assert_eq!(backend.page(&roots, true, "FBim", 1, 0).unwrap().total, 1);
        assert!(matches!(
            backend.page(&["GO:99".into()], true, "FBim", 1, 0),
            Err(ToolError::NotFound { .. })
        ));
    }

    #[test]
    fn a_broad_or_cyclic_graph_cannot_return_an_incomplete_empty_page() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "create table terms(id text primary key);
             create table children(parent text,child text,primary key(parent,child));
             create table members(term text,class text,id text,primary key(term,class,id));
             insert into terms values ('GO:0');
             with recursive n(x) as (select 1 union all select x+1 from n where x<40000)
             insert into children select 'GO:0', 'GO:'||x from n;",
        )
        .unwrap();
        let backend = TermMemberships {
            db: Mutex::new(db),
            annotations: false,
        };
        assert!(matches!(
            backend.page(&["GO:0".into()], true, "FBgn", 1, 200000),
            Err(ToolError::LimitExceeded { .. })
        ));
    }
}
