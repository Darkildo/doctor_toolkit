//! An operator runs this against the local DB or a consistent backup. No HTTP
//! reader, JavaScript, remote assets, personal identifiers or full event JSON.
mod compare;

pub use compare::Comparison;
use std::fmt::Write;

use anyhow::Result;
use rusqlite::{Connection, params, types::ValueRef};

fn cell(out: &mut String, value: ValueRef<'_>) -> Result<()> {
    match value {
        ValueRef::Integer(n) => write!(out, "{n}")?,
        ValueRef::Text(s) => {
            for c in std::str::from_utf8(s)?.chars() {
                match c {
                    '&' => out.push_str("&amp;"),
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    _ => out.push(c),
                }
            }
        }
        _ => out.push('—'),
    }
    Ok(())
}

pub fn render(
    db: &mut Connection,
    days: u32,
    group: Option<i64>,
    limit: u32,
    comparison: Comparison,
) -> Result<String> {
    let tx = db.transaction()?;
    let (start, now, first, last): (i64, i64, String, String) = tx.query_row(
        "SELECT unixepoch('now','start of day') - (?1-1)*86400, unixepoch(),
                date('now','start of day',printf('-%d day',?1-1)), datetime('now')",
        [days],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let mut counts = vec![0i64; days as usize];
    let (total, signatures, versions): (i64, i64, i64) = tx.query_row(
        "SELECT count(*), count(DISTINCT group_id),
                count(DISTINCT json_extract(payload,'$.toolkit_version'))
         FROM events WHERE received BETWEEN ?1 AND ?2 AND (?3 IS NULL OR group_id=?3)",
        params![start, now, group],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    {
        let mut stmt = tx.prepare(
            "SELECT (received-?1)/86400, count(*) FROM events
             WHERE received BETWEEN ?1 AND ?2 AND (?3 IS NULL OR group_id=?3) GROUP BY 1",
        )?;
        let mut rows = stmt.query(params![start, now, group])?;
        while let Some(row) = rows.next()? {
            counts[row.get::<_, u32>(0)? as usize] = row.get(1)?;
        }
    }

    let mut html = include_str!("dashboard.html").to_owned();
    let scope = group.map_or_else(|| "Все группы".into(), |id| format!("Группа #{id}"));
    write!(
        html,
        "<h1>Отчёты о сбоях</h1><p>{scope} · {first} — {last} UTC</p>
        <div class=summary><div>Принято отчётов<strong>{total}</strong></div>
        <div>Групп сбоев<strong>{signatures}</strong></div>
        <div>Версий тулкита<strong>{versions}</strong></div></div>"
    )?;
    if let Some(id) = group {
        comparison.append(&mut html, &tx, start, now, id)?;
    }
    if total == 0 {
        html.push_str("<p>За выбранный период отчётов нет.</p></html>");
        return Ok(html);
    }

    html.push_str("<h2>Поступления по дням</h2><section class=days>");
    let peak = *counts.iter().max().unwrap_or(&1);
    let mut date = tx.prepare("SELECT strftime('%d.%m', ?1, 'unixepoch')")?;
    for (i, n) in counts.iter().enumerate() {
        let label: String = date.query_row([start + 86400 * i as i64], |r| r.get(0))?;
        let height = (92 * n / peak).max(i64::from(*n > 0) * 2);
        write!(
            html,
            "<div class=day>{n}<div class=bar style=\"height:{height}px\"></div>{label}</div>"
        )?;
    }
    write!(
        html,
        "</section><p>По времени приёма в UTC. Текущий день ещё идёт. В каждом рейтинге до {limit} строк.</p>"
    )?;
    for (title, headers, columns, grouping) in [
        (
            "Частые сбои",
            "Группа|Источник|Сборка|Код|Место|Последний раз, UTC|Отчёты",
            "s.id, s.source, s.build, s.code, s.module || '+' || s.offset, datetime(max(e.received),'unixepoch')",
            "s.id",
        ),
        (
            "Версии и параметры запуска",
            "Группа|Тулкит|ОС|Вход|LAA|Live|Отчёты",
            "s.id, e.payload ->> '$.toolkit_version', e.payload ->> '$.os', e.payload ->> '$.mode',
          CASE e.payload ->> '$.laa' WHEN 1 THEN 'да' WHEN 0 THEN 'нет' END,
          CASE e.payload ->> '$.live' WHEN 1 THEN 'да' WHEN 0 THEN 'нет' END",
            "1,2,3,4,5,6",
        ),
        (
            "Контекст загрузки",
            "Группа|Ресурс|Последнее сообщение|Отчёты",
            "s.id, CASE WHEN json_type(e.payload,'$.resource_id')='integer'
              THEN printf('0x%08x', e.payload ->> '$.resource_id') END,
          e.payload ->> '$.messages[0]'",
            "1,2,3",
        ),
    ] {
        // Only static expressions above become SQL. Fields from reports are
        // text nodes, never markup or attributes.
        let mut stmt = tx.prepare(&format!(
            "SELECT {columns}, count(*) AS n FROM events e JOIN signatures s ON s.id=e.group_id
             WHERE e.received BETWEEN ?1 AND ?2 AND (?3 IS NULL OR e.group_id=?3)
             GROUP BY {grouping} ORDER BY n DESC, max(e.received) DESC, max(e.rowid) DESC LIMIT ?4"
        ))?;
        let width = stmt.column_count();
        let mut rows = stmt.query(params![start, now, group, limit])?;
        write!(html, "<h2>{title}</h2><section><table><thead><tr>")?;
        for label in headers.split('|') {
            write!(html, "<th>{label}</th>")?;
        }
        html.push_str("</tr></thead><tbody>");
        while let Some(row) = rows.next()? {
            html.push_str("<tr>");
            for i in 0..width {
                html.push_str("<td>");
                cell(&mut html, row.get_ref(i)?)?;
                html.push_str("</td>");
            }
            html.push_str("</tr>");
        }
        html.push_str("</tbody></table></section>");
    }
    html.push_str("<footer>Прочерк означает отсутствие данных. Число отчётов не показывает долю неудачных запусков. Совпадение места сбоя или ресурса само по себе не доказывает причину.</footer></html>");
    Ok(html)
}
