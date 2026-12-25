//! `balance`: the tables of weapons, people, families, venues, prices and
//! vehicles — shown, changed by cell, column or selection, written as CSV
//! and read back (what the Balance tab of the editor and the MCP tools
//! `balance` and `set_balance` do).

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Args, Subcommand};

use doctor_toolkit::balance::{
    self, Cell, Change, Edit, Other, Plan, Selection, Sheet, TableView, csv,
};
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::workspace::Workspace;

use crate::workspace_cmd::{self, EditMode, ReadMode};

#[derive(Args)]
pub struct BalanceArgs {
    #[command(subcommand)]
    command: BalanceCommand,
}

#[derive(Subcommand)]
enum BalanceCommand {
    /// List the tables with their columns, units and bounds
    List {
        /// One table
        table: Option<String>,
        /// Language of the texts: en or ru
        #[arg(long, default_value = "en")]
        lang: String,
    },
    /// Show a table with the numbers of the game and the workspace
    Show {
        game_dir: PathBuf,
        table: String,
        #[command(flatten)]
        select: Select,
        /// Only the rows the workspace changes
        #[arg(long)]
        changed: bool,
        /// Also show the numbers of another mod: a mod file (.zip), the id of an
        /// installed mod, a project folder or a workspace folder
        #[arg(long, value_name = "MOD")]
        compare: Option<String>,
        /// Only the rows another mod has other numbers in
        #[arg(long, requires = "compare")]
        different: bool,
        /// Language of the names: en or ru
        #[arg(long, default_value = "en")]
        lang: String,
        #[command(flatten)]
        read: ReadMode,
    },
    /// Change cells: a number, a factor or a number to add for every cell
    /// chosen by rows and columns, as one operation
    Set {
        game_dir: PathBuf,
        table: String,
        #[command(flatten)]
        select: Select,
        /// The new number of every chosen cell
        #[arg(long, allow_negative_numbers = true, conflicts_with_all = ["multiply", "add"])]
        value: Option<f64>,
        /// Multiply every chosen cell by this
        #[arg(long, allow_negative_numbers = true, conflicts_with = "add")]
        multiply: Option<f64>,
        /// Add this to every chosen cell
        #[arg(long, allow_negative_numbers = true)]
        add: Option<f64>,
        /// Only print what would change
        #[arg(long)]
        dry_run: bool,
        #[command(flatten)]
        mode: EditMode,
    },
    /// Take the changes of the chosen cells back to the numbers of the game
    Revert {
        game_dir: PathBuf,
        table: String,
        #[command(flatten)]
        select: Select,
        /// Only print what would change
        #[arg(long)]
        dry_run: bool,
        #[command(flatten)]
        mode: EditMode,
    },
    /// Write a table as CSV for Excel or LibreOffice
    Export {
        game_dir: PathBuf,
        table: String,
        #[arg(short, long)]
        output: PathBuf,
        /// Language of the names; ru also takes semicolons and decimal
        /// commas, as spreadsheet programs with Russian settings do
        #[arg(long, default_value = "en")]
        lang: String,
        /// Semicolons and decimal commas (or commas and points) whatever the
        /// language is: `comma` or `point`
        #[arg(long, value_name = "SIGN", value_parser = ["comma", "point"])]
        decimal: Option<String>,
        /// Add a column with the number of the game after every one
        #[arg(long)]
        originals: bool,
        /// Only the rows the workspace changes
        #[arg(long)]
        changed: bool,
        #[command(flatten)]
        read: ReadMode,
    },
    /// Read a table edited in a spreadsheet program: prints what changes and
    /// records it as one operation
    Import {
        game_dir: PathBuf,
        file: PathBuf,
        /// Only print what would change
        #[arg(long)]
        dry_run: bool,
        #[command(flatten)]
        mode: EditMode,
    },
}

/// Cells of a table.
#[derive(Args, Clone, Default)]
struct Select {
    /// Id of a row, or a pattern (`pistol_*`); repeatable. Every row when
    /// absent
    #[arg(long = "row", value_name = "ID")]
    rows: Vec<String>,
    /// Id of a column, or a pattern; repeatable. Every column when absent
    #[arg(long = "column", value_name = "ID")]
    columns: Vec<String>,
    /// Only the rows of this group
    #[arg(long, value_name = "ID")]
    group: Option<String>,
}

impl Select {
    fn of(&self, table: &str) -> Selection {
        Selection {
            table: table.to_owned(),
            rows: self.rows.clone(),
            columns: self.columns.clone(),
            group: self.group.clone(),
        }
    }
}

impl BalanceArgs {
    pub fn may_write_game(&self) -> bool {
        match &self.command {
            BalanceCommand::Set { mode, dry_run, .. }
            | BalanceCommand::Revert { mode, dry_run, .. }
            | BalanceCommand::Import { mode, dry_run, .. } => mode.direct && !dry_run,
            _ => false,
        }
    }
}

pub fn run(args: &BalanceArgs) -> Result<()> {
    match &args.command {
        BalanceCommand::List { table, lang } => list(table.as_deref(), lang),
        BalanceCommand::Show {
            game_dir,
            table,
            select,
            changed,
            compare,
            different,
            lang,
            read,
        } => {
            let (game, ws) = read.open(game_dir)?;
            let mut sheet = Sheet::open(&game, ws.as_ref())?;
            if let Some(other) = compare {
                sheet.compare_with(Some(Other::open(&game, ws.as_ref(), other)?));
            }
            let view = sheet.table(table, lang)?;
            show(&view, &select.of(table), *changed, *different)
        }
        BalanceCommand::Set {
            game_dir,
            table,
            select,
            value,
            multiply,
            add,
            dry_run,
            mode,
        } => {
            let change = balance::change_of(*value, *multiply, *add, false)?;
            edit(game_dir, table, select, change, *dry_run, mode)
        }
        BalanceCommand::Revert {
            game_dir,
            table,
            select,
            dry_run,
            mode,
        } => edit(game_dir, table, select, Change::Revert, *dry_run, mode),
        BalanceCommand::Export {
            game_dir,
            table,
            output,
            lang,
            decimal,
            originals,
            changed,
            read,
        } => {
            let (game, ws) = read.open(game_dir)?;
            let view = Sheet::open(&game, ws.as_ref())?.table(table, lang)?;
            let style = match decimal.as_deref() {
                Some("comma") => csv::Style::RUSSIAN,
                Some(_) => csv::Style::ENGLISH,
                None => csv::Style::of(lang),
            };
            let data = csv::write(
                &view,
                &csv::Options {
                    style,
                    lang,
                    originals: *originals,
                    changed_only: *changed,
                },
            );
            std::fs::write(output, data).with_context(|| output.display().to_string())?;
            out!("{}: {} row(s)", output.display(), view.rows.len());
            Ok(())
        }
        BalanceCommand::Import {
            game_dir,
            file,
            dry_run,
            mode,
        } => {
            let game = GameInstance::open(game_dir)?;
            let data = std::fs::read(file).with_context(|| file.display().to_string())?;
            let import = {
                let ws = Workspace::for_game(&game, mode.workspace_dir.as_deref())?;
                csv::read(&Sheet::open(&game, Some(&ws))?, &data)?
            };
            for what in &import.skipped {
                out!("skipped: {what} is not in table {}", import.table);
            }
            record(&game, &import.edits, *dry_run, mode)
        }
    }
}

fn edit(
    game_dir: &std::path::Path,
    table: &str,
    select: &Select,
    change: Change,
    dry_run: bool,
    mode: &EditMode,
) -> Result<()> {
    let game = GameInstance::open(game_dir)?;
    let edits = {
        let ws = Workspace::for_game(&game, mode.workspace_dir.as_deref())?;
        let view = Sheet::open(&game, Some(&ws))?.table(table, "en")?;
        balance::edits_of(&view, &select.of(table), change)?
    };
    record(&game, &edits, dry_run, mode)
}

fn record(game: &GameInstance, edits: &[Edit], dry_run: bool, mode: &EditMode) -> Result<()> {
    if dry_run {
        let ws = Workspace::for_game(game, mode.workspace_dir.as_deref())?;
        let sheet = Sheet::open(game, Some(&ws))?;
        print_plan(&balance::plan(&sheet, edits)?);
        return Ok(());
    }
    let mut ws = workspace_cmd::open_for_edit(game, mode)?;
    let (plan, label) = balance::apply(game, &mut ws, edits)?;
    print_plan(&plan);
    let Some(label) = label else {
        out!("no change");
        return Ok(());
    };
    out!("{label}");
    let streams = plan
        .edits
        .iter()
        .map(|(stream, _)| game.streams()[*stream].stream_name())
        .collect();
    workspace_cmd::finish_edit(game, &mut ws, mode, streams)
}

fn print_plan(plan: &Plan) {
    for l in &plan.lines {
        let many = match l.count {
            1 => String::new(),
            n => format!(" ({n} things)"),
        };
        out!(
            "{}  {}  {}: {} -> {}{many}{}",
            l.row,
            l.column,
            l.name,
            l.old,
            l.new,
            if l.linked { "  (the same number)" } else { "" }
        );
    }
    for note in &plan.notes {
        out!("note: {note}");
    }
    out!("{} cell(s) change", plan.lines.len());
}

fn list(table: Option<&str>, lang: &str) -> Result<()> {
    let Some(id) = table else {
        for t in balance::tables() {
            out!("{:<12} {}", t.id, t.title.get(lang));
        }
        return Ok(());
    };
    let t = balance::table(id)?;
    out!("{}  {}\n  {}", t.id, t.title.get(lang), t.about.get(lang));
    for g in &t.groups {
        out!("  group {:<14} {}", g.id, g.title.get(lang));
    }
    for c in &t.columns {
        let known = match c.confidence {
            _ if !c.editable() => "shown only".to_owned(),
            known if known.is_confirmed() => known.name().to_owned(),
            known => format!("{}: not confirmed", known.name()),
        };
        out!(
            "  {:<24} {}  {} [{known}]",
            c.id,
            c.heading(lang),
            c.bounds()
        );
        if !c.about.get(lang).is_empty() {
            out!("      {}", c.about.get(lang));
        }
    }
    Ok(())
}

fn show(view: &TableView, selection: &Selection, changed: bool, different: bool) -> Result<()> {
    // Checks the ids, and leaves the rows and columns that were named.
    balance::select(view, selection)?;
    let chosen = |patterns: &[String], id: &str| {
        patterns.is_empty()
            || patterns.iter().any(|p| {
                doctor_toolkit::navigation::search::glob_match(&p.trim().to_lowercase(), id)
            })
    };
    let columns: Vec<usize> = (0..view.table.columns.len())
        .filter(|&i| chosen(&selection.columns, &view.table.columns[i].id))
        .collect();
    let mut shown = 0;
    for row in &view.rows {
        let differs = columns
            .iter()
            .any(|&i| row.cell(i).number().is_some_and(|n| n.differs()));
        if !chosen(&selection.rows, &row.id)
            || selection.group.is_some() && row.group != selection.group
            || changed && !row.changed()
            || different && !differs
        {
            continue;
        }
        shown += 1;
        let many = match row.count {
            1 => String::new(),
            n => format!("  ({n} things)"),
        };
        out!("{}  {}{many}", row.id, row.name);
        for &i in &columns {
            let column = &view.table.columns[i];
            let cell = row.cell(i);
            if *cell == Cell::Empty {
                continue;
            }
            let mut line = format!("  {:<24} {}", column.id, cell.text(column));
            if let Some(n) = cell.number() {
                if n.changed()
                    && let Some(original) = n.original()
                {
                    line += &format!("  (in the game {}", original.text(column));
                    if let Some(percent) = n.percent() {
                        line += &format!(", {percent:+.0}%");
                    }
                    line += ")";
                }
                if n.differs()
                    && let Some(other) = n.other()
                {
                    line += &format!("  other: {}", other.text(column));
                }
                if !n.confidence.is_confirmed() {
                    line += &format!("  [{}: not confirmed]", n.confidence.name());
                }
            }
            out!("{line}");
        }
        if !row.about.is_empty() {
            out!("  {}", row.about);
        }
    }
    out!("{shown} row(s)");
    Ok(())
}
