//! Compare reports, not launch rates. A game group spans reporter releases.
//! Editor and mods signatures include the toolkit version and can move to a
//! new offset, so a second group must be selected by the operator.
use std::fmt::Write;

use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use semver::Version;

#[derive(clap::Args)]
pub struct Comparison {
    /// Compare reports before, on and after a toolkit release (X.Y.Z).
    #[arg(long, requires = "group", value_parser = release)]
    compare_version: Option<Version>,
    /// Include a second editor/mods group in the comparison only.
    #[arg(long, requires = "compare_version", value_parser = clap::value_parser!(i64).range(1..))]
    compare_group: Option<i64>,
}

fn release(text: &str) -> Result<Version, &'static str> {
    Version::parse(text)
        .ok()
        .filter(|v| v.pre.is_empty() && v.build.is_empty())
        .ok_or("expected a release version X.Y.Z")
}

#[derive(Default)]
struct Bucket {
    reports: i64,
    last: Option<String>,
    last_version: Option<Version>,
    mode: i64,
    resource: i64,
    message: i64,
}

impl Comparison {
    pub fn append(
        self,
        html: &mut String,
        db: &Connection,
        start: i64,
        now: i64,
        group: i64,
    ) -> Result<()> {
        let Some(target) = self.compare_version else {
            return Ok(());
        };
        write!(html, "<h2>Проверка исправления · тулкит {target}</h2>")?;
        if let Some(other) = self.compare_group {
            let compatible: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM signatures a JOIN signatures b
                  ON a.source=b.source AND a.code=b.code AND a.module=b.module
                  WHERE a.id=?1 AND b.id=?2 AND a.build<>b.build
                    AND a.source IN ('editor','mods'))",
                [group, other],
                |r| r.get(0),
            )?;
            ensure!(
                compatible,
                "select editor or mods groups with the same source, module and code in different builds"
            );
            write!(
                html,
                "<p>Только для сравнения выбраны группы #{group} и #{other}. Связь между ними указал оператор.</p>"
            )?;
        }
        let source: Option<String> = db
            .query_row("SELECT source FROM signatures WHERE id=?1", [group], |r| {
                r.get(0)
            })
            .optional()?;
        let game = source.as_deref() == Some("game");
        if game {
            html.push_str("<p>Версия тулкита взята из модуля отчётов игры. Версия редактора могла отличаться.</p>");
        } else if source.is_some() && self.compare_group.is_none() {
            html.push_str("<p>В этой группе одна сборка. Для сравнения с другой выберите вторую группу через --compare-group.</p>");
        }

        // Aggregate inside the same read transaction as the rest of the page.
        // No event text or unparsed version reaches this section of the HTML.
        let mut buckets: [Bucket; 4] = Default::default();
        let mut stmt = db.prepare(
            "SELECT payload ->> '$.toolkit_version', count(*), datetime(max(received),'unixepoch'),
                    count(*) FILTER (WHERE payload ->> '$.mode' IN ('level','point','menu')),
                    count(*) FILTER (WHERE json_type(payload,'$.resource_id')='integer'),
                    count(*) FILTER (WHERE json_type(payload,'$.messages[0]')='text')
             FROM events WHERE received BETWEEN ?1 AND ?2 AND group_id IN (?3,?4)
             GROUP BY 1 ORDER BY max(received), max(rowid)",
        )?;
        let mut rows = stmt.query(params![start, now, group, self.compare_group])?;
        while let Some(row) = rows.next()? {
            let version = row.get_ref(0)?.as_str().ok().and_then(|v| release(v).ok());
            let index = match &version {
                Some(v) if v < &target => 0,
                Some(v) if v == &target => 1,
                Some(_) => 2,
                None => 3,
            };
            let b = &mut buckets[index];
            b.reports += row.get::<_, i64>(1)?;
            b.last = row.get(2)?;
            b.last_version = version;
            b.mode += row.get::<_, i64>(3)?;
            b.resource += row.get::<_, i64>(4)?;
            b.message += row.get::<_, i64>(5)?;
        }
        let known = buckets[..3].iter().map(|b| b.reports).sum::<i64>();
        let total = known + buckets[3].reports;
        let newer = buckets[1].reports + buckets[2].reports;
        let status = if buckets[0].reports > 0 && newer > 0 {
            "Есть повторные отчёты в указанной или более новой версии"
        } else {
            "Результат неизвестен. Недостаточно данных для сравнения"
        };
        write!(html, "<p><b>{status}.</b> Начиная с {target} получено отчётов с известной версией — {newer}. Версию удалось определить у {known} из {total}. Отсутствие отчётов не подтверждает исправление.</p>
            <section><table><thead><tr><th>Версии</th><th>Последний приём, UTC</th><th>Версия отчёта</th>")?;
        if game {
            html.push_str("<th>Указан вход</th><th>Есть ID ресурса</th><th>Есть сообщение</th>");
        }
        html.push_str("<th>Отчёты</th></tr></thead><tbody>");
        for (label, b) in ["До", "В указанной", "После", "Неизвестна"]
            .into_iter()
            .zip(buckets)
        {
            let last = b.last.as_deref().unwrap_or("—");
            let version = b.last_version.map_or_else(|| "—".into(), |v| v.to_string());
            write!(
                html,
                "<tr><td>{label}</td><td>{last}</td><td>{version}</td>"
            )?;
            if game {
                write!(
                    html,
                    "<td>{}</td><td>{}</td><td>{}</td>",
                    b.mode, b.resource, b.message
                )?;
            }
            write!(html, "<td>{}</td></tr>", b.reports)?;
        }
        html.push_str("</tbody></table></section>");
        Ok(())
    }
}
