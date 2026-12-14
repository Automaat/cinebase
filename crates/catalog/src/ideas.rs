use crate::Catalog;
use anyhow::{Result, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inspiration {
    pub title: String,
    pub collection: String,
    pub topic: String,
    pub visual: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub photo_required: bool,
    pub photo: Option<i64>,
}

#[derive(Serialize)]
pub struct Idea {
    pub id: i64,
    pub created: i64,
    pub brief: Inspiration,
    pub feedback: String,
}

impl Catalog {
    pub fn add_idea(&self, brief: &Inspiration) -> Result<i64> {
        for text in [&brief.title, &brief.collection, &brief.topic, &brief.visual] {
            ensure!(
                !text.trim().is_empty() && text.len() <= 160 && !text.contains(char::is_control),
                "invalid idea"
            );
        }
        ensure!(
            brief.topic.split(',').any(|t| !t.trim().is_empty()),
            "empty keywords"
        );
        ensure!(
            brief.source.len() <= 1000
                && (brief.source.is_empty() || brief.source.starts_with("https://"))
                && !brief.source.contains(char::is_control),
            "invalid reference"
        );
        ensure!(
            self.0.query_row(
                "SELECT EXISTS(SELECT 1 FROM indexed_media WHERE collection=? AND kind='video')",
                [&brief.collection],
                |r| r.get::<_, bool>(0)
            )?,
            "unknown collection"
        );
        if let Some(id) = brief.photo {
            ensure!(self.0.query_row("SELECT EXISTS(SELECT 1 FROM indexed_media WHERE id=? AND digest IS NOT NULL AND kind='photo')",[id],|r|r.get::<_,bool>(0))?,"expected an indexed Lightroom export");
        }
        self.0.execute(
            "INSERT INTO ideas(brief) VALUES(?)",
            [serde_json::to_string(brief)?],
        )?;
        Ok(self.0.last_insert_rowid())
    }

    pub fn ideas(&self) -> Result<Vec<Idea>> {
        let mut stmt = self
            .0
            .prepare("SELECT id,created,brief,feedback FROM ideas ORDER BY id DESC")?;
        let mut rows = stmt.query([])?;
        let mut out = vec![];
        while let Some(r) = rows.next()? {
            out.push(Idea {
                id: r.get(0)?,
                created: r.get(1)?,
                brief: serde_json::from_str(&r.get::<_, String>(2)?)?,
                feedback: r.get(3)?,
            });
        }
        Ok(out)
    }

    pub fn idea_feedback(&self, id: i64, text: &str) -> Result<()> {
        ensure!(text.len() <= 2000, "oversize feedback");
        ensure!(
            self.0
                .execute("UPDATE ideas SET feedback=? WHERE id=?", params![text, id])?
                == 1,
            "missing idea"
        );
        Ok(())
    }
}
