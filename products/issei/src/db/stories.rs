//! Stories (the work half): the issue text, the repos it touches with
//! their branches, and the agent transcript.

use rusqlite::{OptionalExtension, params};

use super::{Db, now};
use crate::model::{Story, StoryRepo, StorySource, StoryState, Turn, TurnRole};

impl Db {
    /// Insert a story; its `id` is filled in. Refuses a duplicate key.
    pub fn insert_story(&self, s: &mut Story) -> anyhow::Result<()> {
        if self.get_story(&s.key)?.is_some() {
            anyhow::bail!("story `{}` is stored already", s.key);
        }
        self.conn.execute(
            "INSERT INTO stories (key, url, summary, description, status, issue_type, source,
                                  state, fetched_at, created_at, notes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                s.key,
                s.url,
                s.summary,
                s.description,
                s.status,
                s.issue_type,
                s.source.as_str(),
                s.state.as_str(),
                s.fetched_at,
                s.created_at,
                s.notes,
            ],
        )?;
        s.id = Some(self.conn.last_insert_rowid());
        self.set_story_repos(s.id.unwrap(), &s.repos)?;
        Ok(())
    }

    /// Write every text field and the state (repos via
    /// [`Db::set_story_repos`]).
    pub fn update_story(&self, s: &Story) -> anyhow::Result<()> {
        let id = s.id.ok_or_else(|| anyhow::anyhow!("story has no id"))?;
        self.conn.execute(
            "UPDATE stories SET url = ?2, summary = ?3, description = ?4, status = ?5,
                    issue_type = ?6, source = ?7, state = ?8, fetched_at = ?9, notes = ?10
             WHERE id = ?1",
            params![
                id,
                s.url,
                s.summary,
                s.description,
                s.status,
                s.issue_type,
                s.source.as_str(),
                s.state.as_str(),
                s.fetched_at,
                s.notes,
            ],
        )?;
        Ok(())
    }

    /// Replace the developer's notes for a story.
    pub fn set_story_notes(&self, story_id: i64, notes: &str) -> anyhow::Result<()> {
        self.conn.execute(
            "UPDATE stories SET notes = ?2 WHERE id = ?1",
            params![story_id, notes],
        )?;
        Ok(())
    }

    pub fn set_story_state(&self, story_id: i64, state: StoryState) -> anyhow::Result<()> {
        self.conn.execute(
            "UPDATE stories SET state = ?2 WHERE id = ?1",
            params![story_id, state.as_str()],
        )?;
        Ok(())
    }

    /// Replace the repo set of a story (order kept).
    pub fn set_story_repos(&self, story_id: i64, repos: &[StoryRepo]) -> anyhow::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM story_repos WHERE story_id = ?1", [story_id])?;
        for (i, r) in repos.iter().enumerate() {
            tx.execute(
                "INSERT INTO story_repos (story_id, project_id, branch, position)
                 VALUES (?1, ?2, ?3, ?4)",
                params![story_id, r.project_id, r.branch, i as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_story_branch(
        &self,
        story_id: i64,
        project_id: i64,
        branch: Option<&str>,
    ) -> anyhow::Result<()> {
        self.conn.execute(
            "UPDATE story_repos SET branch = ?3 WHERE story_id = ?1 AND project_id = ?2",
            params![story_id, project_id, branch],
        )?;
        Ok(())
    }

    pub fn list_stories(&self) -> anyhow::Result<Vec<Story>> {
        let mut st = self.conn.prepare(
            "SELECT id, key, url, summary, description, status, issue_type, source, state,
                    fetched_at, created_at, notes
             FROM stories ORDER BY created_at DESC, id DESC",
        )?;
        let rows = st.query_map([], story_row)?;
        let mut out = Vec::new();
        for r in rows {
            let mut s = r?;
            s.repos = self.story_repos(s.id.unwrap())?;
            out.push(s);
        }
        Ok(out)
    }

    pub fn get_story(&self, key: &str) -> anyhow::Result<Option<Story>> {
        let s = self
            .conn
            .query_row(
                "SELECT id, key, url, summary, description, status, issue_type, source, state,
                        fetched_at, created_at, notes
                 FROM stories WHERE key = ?1 COLLATE NOCASE",
                [key],
                story_row,
            )
            .optional()?;
        match s {
            Some(mut s) => {
                s.repos = self.story_repos(s.id.unwrap())?;
                Ok(Some(s))
            }
            None => Ok(None),
        }
    }

    fn story_repos(&self, story_id: i64) -> anyhow::Result<Vec<StoryRepo>> {
        let mut st = self.conn.prepare(
            "SELECT p.id, p.slug, p.root, r.branch
             FROM story_repos r JOIN projects p ON p.id = r.project_id
             WHERE r.story_id = ?1 ORDER BY r.position",
        )?;
        let rows = st.query_map([story_id], |r| {
            Ok(StoryRepo {
                project_id: r.get(0)?,
                slug: r.get(1)?,
                root: std::path::PathBuf::from(r.get::<_, String>(2)?),
                branch: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn delete_story(&self, key: &str) -> anyhow::Result<bool> {
        let n = self
            .conn
            .execute("DELETE FROM stories WHERE key = ?1 COLLATE NOCASE", [key])?;
        Ok(n > 0)
    }

    pub fn add_turn(&self, story_id: i64, role: TurnRole, body: &str) -> anyhow::Result<i64> {
        self.conn.execute(
            "INSERT INTO story_turns (story_id, role, body, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![story_id, role.as_str(), body, now()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_turns(&self, story_id: i64) -> anyhow::Result<Vec<Turn>> {
        let mut st = self.conn.prepare(
            "SELECT id, story_id, role, body, created_at FROM story_turns
             WHERE story_id = ?1 ORDER BY id",
        )?;
        let rows = st.query_map([story_id], |r| {
            Ok(Turn {
                id: r.get(0)?,
                story_id: r.get(1)?,
                role: TurnRole::parse(&r.get::<_, String>(2)?),
                body: r.get(3)?,
                created_at: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The last `limit` turns, oldest first: what the chat keeps in
    /// memory (the rest is read back with [`Db::turns_before`]).
    pub fn recent_turns(&self, story_id: i64, limit: usize) -> anyhow::Result<Vec<Turn>> {
        let mut t = self.turns_where(story_id, i64::MAX, i64::MIN, limit)?;
        t.reverse();
        Ok(t)
    }

    /// Up to `limit` turns stored before turn `before`, oldest first:
    /// the page above what the chat shows.
    pub fn turns_before(
        &self,
        story_id: i64,
        before: i64,
        limit: usize,
    ) -> anyhow::Result<Vec<Turn>> {
        let mut t = self.turns_where(story_id, before, i64::MIN, limit)?;
        t.reverse();
        Ok(t)
    }

    /// The turns `from <= id < to`, oldest first.
    pub fn turns_between(&self, story_id: i64, from: i64, to: i64) -> anyhow::Result<Vec<Turn>> {
        let mut t = self.turns_where(story_id, to, from.saturating_sub(1), usize::MAX)?;
        t.reverse();
        Ok(t)
    }

    /// `after < id < before`, newest first, `limit` at most.
    fn turns_where(
        &self,
        story_id: i64,
        before: i64,
        after: i64,
        limit: usize,
    ) -> anyhow::Result<Vec<Turn>> {
        let mut st = self.conn.prepare(
            "SELECT id, story_id, role, body, created_at FROM story_turns
             WHERE story_id = ?1 AND id < ?2 AND id > ?3 ORDER BY id DESC LIMIT ?4",
        )?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = st.query_map(params![story_id, before, after, limit], |r| {
            Ok(Turn {
                id: r.get(0)?,
                story_id: r.get(1)?,
                role: TurnRole::parse(&r.get::<_, String>(2)?),
                body: r.get(3)?,
                created_at: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn clear_turns(&self, story_id: i64) -> anyhow::Result<()> {
        self.conn
            .execute("DELETE FROM story_turns WHERE story_id = ?1", [story_id])?;
        Ok(())
    }
}

fn story_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Story> {
    Ok(Story {
        id: Some(r.get(0)?),
        key: r.get(1)?,
        url: r.get(2)?,
        summary: r.get(3)?,
        description: r.get(4)?,
        status: r.get(5)?,
        issue_type: r.get(6)?,
        source: StorySource::parse(&r.get::<_, String>(7)?),
        state: StoryState::parse(&r.get::<_, String>(8)?),
        fetched_at: r.get(9)?,
        created_at: r.get(10)?,
        repos: Vec::new(),
        notes: r.get(11)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Project;

    fn project(db: &Db, slug: &str) -> i64 {
        let mut p = Project {
            id: None,
            slug: slug.into(),
            name: slug.into(),
            root: std::path::PathBuf::from(format!("/tmp/{slug}")),
            apps: Vec::new(),
            added_at: now(),
        };
        db.insert_project(&mut p).unwrap();
        p.id.unwrap()
    }

    #[test]
    fn stories_round_trip_with_repos_and_turns() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let api = project(&db, "api");
        let web = project(&db, "web");
        let mut s = Story::new("PAY-12");
        s.summary = "Add refunds".into();
        s.description = "As a user…".into();
        s.source = StorySource::Jira;
        s.repos = vec![
            StoryRepo {
                project_id: api,
                slug: "api".into(),
                root: "/tmp/api".into(),
                branch: None,
            },
            StoryRepo {
                project_id: web,
                slug: "web".into(),
                root: "/tmp/web".into(),
                branch: None,
            },
        ];
        db.insert_story(&mut s).unwrap();
        assert!(
            db.insert_story(&mut Story::new("pay-12")).is_err(),
            "duplicate key"
        );

        let got = db.get_story("pay-12").unwrap().unwrap();
        assert_eq!(got.summary, "Add refunds");
        assert_eq!(got.source, StorySource::Jira);
        assert_eq!(got.repos.len(), 2);
        assert_eq!(got.repos[0].slug, "api");

        db.set_story_branch(got.id.unwrap(), api, Some("feature/pay-12-add-refunds"))
            .unwrap();
        db.set_story_state(got.id.unwrap(), StoryState::Prepared)
            .unwrap();
        db.add_turn(got.id.unwrap(), TurnRole::User, "do it")
            .unwrap();
        db.add_turn(got.id.unwrap(), TurnRole::Agent, "done")
            .unwrap();
        let again = db.list_stories().unwrap();
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].state, StoryState::Prepared);
        assert_eq!(
            again[0].repos[0].branch.as_deref(),
            Some("feature/pay-12-add-refunds")
        );
        let turns = db.list_turns(got.id.unwrap()).unwrap();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[1].role, TurnRole::Agent);

        // Deleting a project drops it from the story; deleting the story
        // drops its turns.
        db.delete_project("web").unwrap();
        assert_eq!(db.get_story("PAY-12").unwrap().unwrap().repos.len(), 1);
        assert!(db.delete_story("PAY-12").unwrap());
        let n: i64 = db
            .conn()
            .query_row("SELECT count(*) FROM story_turns", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }
}
