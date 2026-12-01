use std::io::IsTerminal;

use chrono::{Datelike, Local, NaiveDate, NaiveTime};
use clap::{Parser, Subcommand};
use crossterm::style::{Color, Stylize};

use crate::calc;
use crate::model::{Absence, GoalPeriod, TimeEntry};
use crate::parse;
use crate::storage;

const ACCENT: Color = Color::Cyan;
const DANGER: Color = Color::Red;
const SUCCESS: Color = Color::Green;
const MUTED: Color = Color::DarkGrey;

/// Minimal ANSI coloring for `clockout status`, mirroring the TUI's
/// palette (accent/danger/success) so the two feel consistent. Skipped
/// entirely when stdout isn't a terminal (e.g. piped to a file or into
/// `grep`), so redirected output stays plain text.
struct Paint {
    enabled: bool,
}

impl Paint {
    fn new() -> Self {
        Paint {
            enabled: std::io::stdout().is_terminal(),
        }
    }

    fn color(&self, s: impl Into<String>, color: Color) -> String {
        let s = s.into();
        if self.enabled {
            s.with(color).bold().to_string()
        } else {
            s
        }
    }

    fn bold(&self, s: impl Into<String>) -> String {
        let s = s.into();
        if self.enabled {
            s.bold().to_string()
        } else {
            s
        }
    }

    fn muted(&self, s: impl Into<String>) -> String {
        let s = s.into();
        if self.enabled {
            s.with(MUTED).to_string()
        } else {
            s
        }
    }
}

#[derive(Parser)]
#[command(
    name = "clockout",
    version,
    about = "CLI and TUI to track worked hours against a weekly goal, and see what time you can leave for the day"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Log a worked time range, e.g. `clockout log 8:00-12:00`
    Log {
        /// Time range, e.g. "8:00-12:00"
        range: String,
        /// Relative day: "today" or "yesterday" (default: today)
        #[arg(long, conflicts_with = "date")]
        day: Option<String>,
        /// Explicit date, e.g. 2026-09-08
        #[arg(long, conflicts_with = "day")]
        date: Option<NaiveDate>,
    },
    /// Start an open-ended block, e.g. `clockout start 12:35` (default: now)
    Start {
        time: Option<String>,
        #[arg(long, conflicts_with = "date")]
        day: Option<String>,
        #[arg(long, conflicts_with = "day")]
        date: Option<NaiveDate>,
    },
    /// Close the open block started with `clockout start` (default: now)
    End { time: Option<String> },
    /// Close the open block (if any) and show where you stand for the day
    Done { time: Option<String> },
    /// Print a one-shot plain-text summary
    Status,
    /// Launch the interactive dashboard (also the default with no subcommand)
    Tui,
    /// List logged entries
    List {
        /// Show all entries instead of just this week's
        #[arg(long)]
        all: bool,
    },
    /// Show weekly totals, one week per row and one day per column
    History,
    /// Edit an existing entry by id
    Edit {
        id: u64,
        #[arg(long)]
        range: Option<String>,
        #[arg(long)]
        date: Option<NaiveDate>,
    },
    /// Delete an entry by id
    Delete { id: u64 },
    /// Manage the weekly-hours goal over time
    Goal {
        #[command(subcommand)]
        action: GoalCommand,
    },
    /// Record absences (sick days, vacation, etc.) that don't accrue time debt
    Absence {
        #[command(subcommand)]
        action: AbsenceCommand,
    },
}

#[derive(Subcommand)]
pub enum GoalCommand {
    /// Set a new weekly-hours goal, effective from a date (default: today)
    Set {
        hours: f64,
        #[arg(long)]
        from: Option<NaiveDate>,
    },
    /// List all goal periods
    List,
    /// Edit an existing goal period by id
    Edit {
        id: u64,
        #[arg(long)]
        hours: Option<f64>,
        #[arg(long)]
        from: Option<NaiveDate>,
    },
    /// Delete a goal period by id
    Delete { id: u64 },
}

#[derive(Subcommand)]
pub enum AbsenceCommand {
    /// Mark a day absent, e.g. `clockout absence add --day yesterday --reason sick`,
    /// or just part of it, e.g. `clockout absence add 13:00-15:00 --reason doctor`
    Add {
        /// Time range, e.g. "13:00-15:00" (default: the whole day)
        range: Option<String>,
        /// Relative day: "today" or "yesterday" (default: today)
        #[arg(long, conflicts_with = "date")]
        day: Option<String>,
        /// Explicit date, e.g. 2026-09-08
        #[arg(long, conflicts_with = "day")]
        date: Option<NaiveDate>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// List all absences
    List,
    /// Edit an existing absence by id
    Edit {
        id: u64,
        #[arg(long)]
        date: Option<NaiveDate>,
        /// Make it cover just this time range, e.g. "13:00-15:00"
        #[arg(long, conflicts_with = "whole_day")]
        range: Option<String>,
        /// Make it cover the whole day instead of a time range
        #[arg(long)]
        whole_day: bool,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Delete an absence by id
    Delete { id: u64 },
}

fn resolve_date(
    day: &Option<String>,
    date: &Option<NaiveDate>,
    today: NaiveDate,
) -> Result<NaiveDate, String> {
    if let Some(date) = date {
        return Ok(*date);
    }
    if let Some(day) = day {
        return parse::resolve_day_spec(day, today);
    }
    Ok(today)
}

pub fn run(command: Command) -> anyhow::Result<()> {
    let today = Local::now().date_naive();
    match command {
        Command::Log { range, day, date } => cmd_log(range, day, date, today),
        Command::Start { time, day, date } => cmd_start(time, day, date, today),
        Command::End { time } => cmd_end(time),
        Command::Done { time } => cmd_done(time, today),
        Command::Status => cmd_status(today),
        Command::Tui => crate::tui::run(),
        Command::List { all } => cmd_list(all, today),
        Command::History => cmd_history(today),
        Command::Edit { id, range, date } => cmd_edit(id, range, date),
        Command::Delete { id } => cmd_delete(id),
        Command::Goal { action } => cmd_goal(action, today),
        Command::Absence { action } => cmd_absence(action, today),
    }
}

fn cmd_log(
    range: String,
    day: Option<String>,
    date: Option<NaiveDate>,
    today: NaiveDate,
) -> anyhow::Result<()> {
    let entry_date = resolve_date(&day, &date, today).map_err(|e| anyhow::anyhow!(e))?;
    let (start, end) = parse::parse_range(&range).map_err(|e| anyhow::anyhow!(e))?;

    let candidate = storage::with_entries(|data| {
        if let Some(open) = calc::open_entry(&data.entries) {
            anyhow::bail!(
                "open block #{} ({} {}-…) needs `clockout end` first",
                open.id,
                open.date,
                open.start.format("%H:%M")
            );
        }
        if let Some(a) = calc::absence_on(&data.absences, entry_date)
            && calc::absence_blocks(a, start, end)
        {
            anyhow::bail!("{entry_date} overlaps an absence - delete or adjust it first");
        }
        let candidate = TimeEntry {
            id: data.next_id,
            date: entry_date,
            start,
            end: Some(end),
        };
        if let Some(conflict) = data
            .entries
            .iter()
            .find(|e| e.date == entry_date && calc::overlaps(e, &candidate))
        {
            anyhow::bail!(
                "range {}-{} overlaps existing entry #{} ({}-{})",
                start.format("%H:%M"),
                end.format("%H:%M"),
                conflict.id,
                conflict.start.format("%H:%M"),
                calc::format_end(conflict.end),
            );
        }

        data.next_id += 1;
        data.entries.push(candidate.clone());
        Ok(candidate)
    })?;
    println!(
        "logged #{}: {} {}-{}",
        candidate.id,
        entry_date,
        start.format("%H:%M"),
        end.format("%H:%M")
    );
    Ok(())
}

fn cmd_start(
    time: Option<String>,
    day: Option<String>,
    date: Option<NaiveDate>,
    today: NaiveDate,
) -> anyhow::Result<()> {
    let entry_date = resolve_date(&day, &date, today).map_err(|e| anyhow::anyhow!(e))?;
    let start = match time {
        Some(t) => parse::parse_time(&t).map_err(|e| anyhow::anyhow!(e))?,
        None => {
            let cfg = storage::load_config()?;
            calc::round_to_nearest_minutes(Local::now().time(), cfg.round_to_minutes)
        }
    };
    let candidate = storage::with_entries(|data| {
        if let Some(open) = calc::open_entry(&data.entries) {
            anyhow::bail!(
                "already have an open block #{} ({} {}-…) - run `clockout end` first",
                open.id,
                open.date,
                open.start.format("%H:%M")
            );
        }
        let end_of_day = NaiveTime::from_hms_opt(23, 59, 59).unwrap();
        if let Some(a) = calc::absence_on(&data.absences, entry_date)
            && calc::absence_blocks(a, start, end_of_day)
        {
            anyhow::bail!("{entry_date} overlaps an absence - delete or adjust it first");
        }
        let candidate = TimeEntry {
            id: data.next_id,
            date: entry_date,
            start,
            end: None,
        };
        if let Some(conflict) = data
            .entries
            .iter()
            .find(|e| e.date == entry_date && calc::overlaps(e, &candidate))
        {
            anyhow::bail!(
                "start {} overlaps existing entry #{} ({}-{})",
                start.format("%H:%M"),
                conflict.id,
                conflict.start.format("%H:%M"),
                calc::format_end(conflict.end),
            );
        }

        data.next_id += 1;
        data.entries.push(candidate.clone());
        Ok(candidate)
    })?;
    println!(
        "started #{}: {} {}-…",
        candidate.id,
        entry_date,
        start.format("%H:%M")
    );
    Ok(())
}

/// Closes the open block (if any) at `time` (parsed, default: now).
/// Returns `None` if there was nothing open to close - not an error,
/// since `cmd_done` treats "already clocked out" as fine. Shared by
/// `cmd_end` (which errors on `None`) and `cmd_done` (which doesn't).
fn close_open_block(
    time: Option<String>,
) -> anyhow::Result<Option<(u64, NaiveDate, NaiveTime, NaiveTime)>> {
    storage::with_entries(|data| {
        let Some(idx) = data.entries.iter().position(|e| e.end.is_none()) else {
            return Ok(None);
        };
        let (id, entry_date, start) = (
            data.entries[idx].id,
            data.entries[idx].date,
            data.entries[idx].start,
        );
        let end = match &time {
            Some(t) => parse::parse_time(t).map_err(|e| anyhow::anyhow!(e))?,
            None => {
                let cfg = storage::load_config()?;
                calc::round_end_for_closing(Local::now().time(), start, cfg.round_to_minutes)
            }
        };
        if start >= end {
            anyhow::bail!(
                "end {} must be after start {}",
                end.format("%H:%M"),
                start.format("%H:%M")
            );
        }
        let candidate = TimeEntry {
            id,
            date: entry_date,
            start,
            end: Some(end),
        };
        if let Some(conflict) = data
            .entries
            .iter()
            .find(|e| e.id != id && e.date == entry_date && calc::overlaps(e, &candidate))
        {
            anyhow::bail!(
                "end {} overlaps existing entry #{} ({}-{})",
                end.format("%H:%M"),
                conflict.id,
                conflict.start.format("%H:%M"),
                calc::format_end(conflict.end),
            );
        }

        data.entries[idx].end = Some(end);
        Ok(Some((id, entry_date, start, end)))
    })
}

fn cmd_end(time: Option<String>) -> anyhow::Result<()> {
    let (id, entry_date, start, end) = close_open_block(time)?
        .ok_or_else(|| anyhow::anyhow!("no open block - run `clockout start` first"))?;
    println!(
        "ended #{}: {} {}-{}",
        id,
        entry_date,
        start.format("%H:%M"),
        end.format("%H:%M")
    );
    Ok(())
}

/// Closes the open block at now (if any - a no-op otherwise, not an
/// error), then shows the same summary `cmd_status` does, with its
/// "Clocked out at" line - nothing is written for this beyond the close
/// itself; the debt/surplus shown is already always live-derived from
/// entries, never stored, and `cmd_status` only shows "Clocked out at"
/// here because `done` (not plain `end`) is what's asking for it.
fn cmd_done(time: Option<String>, today: NaiveDate) -> anyhow::Result<()> {
    if let Some((id, entry_date, start, end)) = close_open_block(time)? {
        println!(
            "ended #{}: {} {}-{}",
            id,
            entry_date,
            start.format("%H:%M"),
            end.format("%H:%M")
        );
    }
    cmd_status_inner(today, true)
}

fn cmd_status(today: NaiveDate) -> anyhow::Result<()> {
    cmd_status_inner(today, false)
}

/// `just_clocked_out` is true only when called from `cmd_done` within the
/// same process, so its "Clocked out at" line reflects that explicit
/// action rather than just every block happening to be closed - nothing is
/// stored for this, it only ever applies to the invocation that asked.
fn cmd_status_inner(today: NaiveDate, just_clocked_out: bool) -> anyhow::Result<()> {
    let cfg = storage::load_config()?;
    let data = storage::load_entries()?;
    let now = Local::now().time();
    let paint = Paint::new();

    let worked_today = calc::worked_minutes(&calc::entries_on(&data.entries, today), today, now);
    let target_today = calc::daily_target_minutes(&data.goal_periods, &data.absences, today);
    let left_today = calc::minutes_left_today(
        &data.entries,
        &data.goal_periods,
        &data.absences,
        today,
        now,
    );

    let (week_start, _) = calc::week_bounds(today);
    let worked_week = calc::worked_minutes(
        &calc::entries_in_week(&data.entries, week_start),
        today,
        now,
    );
    let goal_week =
        calc::weekly_goal_minutes_for_week(&data.goal_periods, &data.absences, week_start);
    let left_week = calc::minutes_left_week(
        &data.entries,
        &data.goal_periods,
        &data.absences,
        today,
        now,
    );

    println!(
        "{}",
        paint.bold(format!("{} ({})", today, today.format("%A")))
    );
    if target_today == 0 {
        if let Some(absence) = calc::absence_on(&data.absences, today) {
            let tail = absence
                .reason
                .as_deref()
                .map(|r| format!(" ({r})"))
                .unwrap_or_default();
            println!("{}", paint.bold(format!("Absent today{tail}")));
        } else {
            println!(
                "No target today — logged {}",
                paint.bold(calc::format_hm(worked_today))
            );
        }
    } else {
        let left_color = if left_today == 0 { SUCCESS } else { ACCENT };
        println!(
            "Today:     {} / {} target ({} left)",
            paint.bold(calc::format_hm(worked_today)),
            calc::format_hm(target_today),
            paint.color(calc::format_hm(left_today), left_color)
        );
        // Any absence reaching this branch must be a partial one - a
        // whole-day absence always zeroes target_today, handled above.
        if let Some(a) = calc::absence_on(&data.absences, today)
            && let (Some(s), Some(e)) = (a.start, a.end)
        {
            let tail = a
                .reason
                .as_deref()
                .map(|r| format!(" ({r})"))
                .unwrap_or_default();
            println!(
                "Absent:    {}",
                paint.color(
                    format!("{}-{}{tail}", s.format("%H:%M"), e.format("%H:%M")),
                    ACCENT
                )
            );
        }
        let clocked_out_on = just_clocked_out.then_some(today);
        if let Some(clocked_out) = calc::clocked_out_at(&data.entries, clocked_out_on, today) {
            println!(
                "Clocked out: {}",
                paint.color(clocked_out.format("%H:%M").to_string(), SUCCESS)
            );
        } else {
            let leave = calc::leave_time(
                &data.entries,
                &data.goal_periods,
                &data.absences,
                &cfg,
                today,
                now,
            );
            println!(
                "Leave at:  {}",
                paint.color(leave.format("%H:%M").to_string(), ACCENT)
            );
        }
    }
    let week_left_color = if left_week == 0 { SUCCESS } else { ACCENT };
    println!(
        "This week: {} / {} goal ({} left)",
        paint.bold(calc::format_hm(worked_week)),
        calc::format_hm(goal_week),
        paint.color(calc::format_hm(left_week), week_left_color)
    );
    let debt = calc::time_debt_minutes(
        &data.entries,
        &data.goal_periods,
        &data.absences,
        today,
        now,
        just_clocked_out,
    );
    if debt > 0 {
        let clear_debt_by = calc::leave_time_debt(
            &data.entries,
            &data.goal_periods,
            &data.absences,
            &cfg,
            today,
            now,
            just_clocked_out,
        );
        println!(
            "Time debt: {} · clear by {}",
            paint.color(calc::format_hm(debt), DANGER),
            paint.color(clear_debt_by.format("%H:%M").to_string(), ACCENT)
        );
    } else {
        let surplus = calc::time_surplus_minutes(
            &data.entries,
            &data.goal_periods,
            &data.absences,
            today,
            now,
            just_clocked_out,
        );
        if surplus > 0 {
            println!(
                "Time debt: {}",
                paint.color(format!("-{}", calc::format_hm(surplus)), SUCCESS)
            );
        }
    }
    if let Some(open) = calc::open_entry(&data.entries) {
        println!(
            "Open block: {} started {} {}",
            open.date,
            paint.color(open.start.format("%H:%M").to_string(), ACCENT),
            paint.muted("(`clockout end` to close)")
        );
    }
    Ok(())
}

fn cmd_list(all: bool, today: NaiveDate) -> anyhow::Result<()> {
    let data = storage::load_entries()?;
    let mut entries: Vec<&TimeEntry> = if all {
        data.entries.iter().collect()
    } else {
        let (week_start, _) = calc::week_bounds(today);
        calc::entries_in_week(&data.entries, week_start)
    };
    entries.sort_by_key(|e| (e.date, e.start));
    if entries.is_empty() {
        println!("no entries");
        return Ok(());
    }
    for e in entries {
        println!(
            "#{:<4} {} {}-{}",
            e.id,
            e.date,
            e.start.format("%H:%M"),
            calc::format_end(e.end)
        );
    }
    Ok(())
}

const DAY_LABELS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn cmd_history(today: NaiveDate) -> anyhow::Result<()> {
    let cfg = storage::load_config()?;
    let data = storage::load_entries()?;
    let now = Local::now().time();

    let day_indices: Vec<usize> = (0..7).filter(|&i| !(cfg.hide_weekends && i >= 5)).collect();

    print!("{:<8}", "");
    for &i in &day_indices {
        print!("{:>7}", DAY_LABELS[i]);
    }
    println!("{:>12}", "Total");

    let (current_week_start, _) = calc::week_bounds(today);
    let rows = calc::history_weeks(
        &data.entries,
        &data.goal_periods,
        &data.absences,
        today,
        now,
    );
    for row in rows.iter().rev() {
        let marker = if row.week_start == current_week_start {
            "*"
        } else {
            " "
        };
        print!(
            "{:<8}",
            format!("W{:02}{marker}", row.week_start.iso_week().week())
        );
        for &i in &day_indices {
            let (day, worked) = row.day_totals[i];
            let cell = if day > today {
                "-".to_string()
            } else {
                calc::format_hm(worked)
            };
            print!("{cell:>7}");
        }
        println!(
            "{:>12}",
            format!(
                "{}/{}",
                calc::format_hm(row.worked_week),
                calc::format_hm(row.goal_week)
            )
        );
    }
    Ok(())
}

fn cmd_edit(id: u64, range: Option<String>, date: Option<NaiveDate>) -> anyhow::Result<()> {
    let updated = storage::with_entries(|data| {
        let idx = data
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or_else(|| anyhow::anyhow!("no entry with id {id}"))?;

        let mut updated = data.entries[idx].clone();
        if let Some(date) = date {
            updated.date = date;
        }
        if let Some(range) = &range {
            let (start, end) = parse::parse_range(range).map_err(|e| anyhow::anyhow!(e))?;
            updated.start = start;
            updated.end = Some(end);
        }

        if let Some(conflict) = data
            .entries
            .iter()
            .find(|e| e.id != id && e.date == updated.date && calc::overlaps(e, &updated))
        {
            anyhow::bail!(
                "range {}-{} overlaps existing entry #{} ({}-{})",
                updated.start.format("%H:%M"),
                calc::format_end(updated.end),
                conflict.id,
                conflict.start.format("%H:%M"),
                calc::format_end(conflict.end),
            );
        }

        data.entries[idx] = updated.clone();
        Ok(updated)
    })?;
    println!(
        "updated #{}: {} {}-{}",
        updated.id,
        updated.date,
        updated.start.format("%H:%M"),
        calc::format_end(updated.end)
    );
    Ok(())
}

fn cmd_delete(id: u64) -> anyhow::Result<()> {
    storage::with_entries(|data| {
        let len_before = data.entries.len();
        data.entries.retain(|e| e.id != id);
        if data.entries.len() == len_before {
            anyhow::bail!("no entry with id {id}");
        }
        Ok(())
    })?;
    println!("deleted #{id}");
    Ok(())
}

fn cmd_goal(action: GoalCommand, today: NaiveDate) -> anyhow::Result<()> {
    match action {
        GoalCommand::Set { hours, from } => cmd_goal_set(hours, from, today),
        GoalCommand::List => cmd_goal_list(today),
        GoalCommand::Edit { id, hours, from } => cmd_goal_edit(id, hours, from),
        GoalCommand::Delete { id } => cmd_goal_delete(id),
    }
}

fn cmd_goal_set(hours: f64, from: Option<NaiveDate>, today: NaiveDate) -> anyhow::Result<()> {
    if hours <= 0.0 {
        anyhow::bail!("hours must be positive");
    }
    let effective_from = from.unwrap_or(today);
    let period = storage::with_entries(|data| {
        if calc::goal_period_date_conflicts(&data.goal_periods, effective_from, None) {
            anyhow::bail!(
                "a goal period already starts {effective_from} - use `clockout goal edit` instead"
            );
        }
        let period = GoalPeriod {
            id: data.next_id,
            effective_from,
            weekly_goal_hours: hours,
        };
        data.next_id += 1;
        data.goal_periods.push(period.clone());
        Ok(period)
    })?;
    println!(
        "set goal #{}: {}h/week from {}",
        period.id, period.weekly_goal_hours, period.effective_from
    );
    Ok(())
}

fn cmd_goal_list(today: NaiveDate) -> anyhow::Result<()> {
    let data = storage::load_entries()?;
    let mut periods: Vec<&GoalPeriod> = data.goal_periods.iter().collect();
    periods.sort_by_key(|p| p.effective_from);
    if periods.is_empty() {
        println!("no goal periods");
        return Ok(());
    }
    let current_id = calc::current_goal_period(&data.goal_periods, today).map(|p| p.id);
    for p in periods {
        let marker = if Some(p.id) == current_id { "*" } else { " " };
        println!(
            "#{:<4} {} {}h/week{marker}",
            p.id, p.effective_from, p.weekly_goal_hours
        );
    }
    Ok(())
}

fn cmd_goal_edit(id: u64, hours: Option<f64>, from: Option<NaiveDate>) -> anyhow::Result<()> {
    if let Some(hours) = hours
        && hours <= 0.0
    {
        anyhow::bail!("hours must be positive");
    }
    let updated = storage::with_entries(|data| {
        let idx = data
            .goal_periods
            .iter()
            .position(|p| p.id == id)
            .ok_or_else(|| anyhow::anyhow!("no goal period with id {id}"))?;

        let mut updated = data.goal_periods[idx].clone();
        if let Some(hours) = hours {
            updated.weekly_goal_hours = hours;
        }
        if let Some(from) = from {
            updated.effective_from = from;
        }

        if calc::goal_period_date_conflicts(&data.goal_periods, updated.effective_from, Some(id)) {
            anyhow::bail!("a goal period already starts {}", updated.effective_from);
        }

        data.goal_periods[idx] = updated.clone();
        Ok(updated)
    })?;
    println!(
        "updated goal #{}: {}h/week from {}",
        updated.id, updated.weekly_goal_hours, updated.effective_from
    );
    Ok(())
}

fn cmd_goal_delete(id: u64) -> anyhow::Result<()> {
    storage::with_entries(|data| {
        if data.goal_periods.len() <= 1 {
            anyhow::bail!("can't delete the only remaining goal period");
        }
        let len_before = data.goal_periods.len();
        data.goal_periods.retain(|p| p.id != id);
        if data.goal_periods.len() == len_before {
            anyhow::bail!("no goal period with id {id}");
        }
        Ok(())
    })?;
    println!("deleted goal #{id}");
    Ok(())
}

fn cmd_absence(action: AbsenceCommand, today: NaiveDate) -> anyhow::Result<()> {
    match action {
        AbsenceCommand::Add {
            range,
            day,
            date,
            reason,
        } => cmd_absence_add(range, day, date, reason, today),
        AbsenceCommand::List => cmd_absence_list(),
        AbsenceCommand::Edit {
            id,
            date,
            range,
            whole_day,
            reason,
        } => cmd_absence_edit(id, date, range, whole_day, reason),
        AbsenceCommand::Delete { id } => cmd_absence_delete(id),
    }
}

/// "DATE[ START-END][ (REASON)]", shared by `absence add`/`list`/`edit`.
fn absence_summary(a: &Absence) -> String {
    let range = match (a.start, a.end) {
        (Some(s), Some(e)) => format!(" {}-{}", s.format("%H:%M"), e.format("%H:%M")),
        _ => String::new(),
    };
    let tail = a
        .reason
        .as_deref()
        .map(|r| format!(" ({r})"))
        .unwrap_or_default();
    format!("{}{range}{tail}", a.date)
}

fn cmd_absence_add(
    range: Option<String>,
    day: Option<String>,
    date: Option<NaiveDate>,
    reason: Option<String>,
    today: NaiveDate,
) -> anyhow::Result<()> {
    let absence_date = resolve_date(&day, &date, today).map_err(|e| anyhow::anyhow!(e))?;
    let (start, end) = match range {
        Some(r) => {
            let (start, end) = parse::parse_range(&r).map_err(|e| anyhow::anyhow!(e))?;
            (Some(start), Some(end))
        }
        None => (None, None),
    };
    let absence = storage::with_entries(|data| {
        if calc::absence_date_conflicts(&data.absences, absence_date, None) {
            anyhow::bail!("{absence_date} is already marked absent");
        }
        let absence = Absence {
            id: data.next_id,
            date: absence_date,
            start,
            end,
            reason,
        };
        if calc::absence_overlaps_entries(&data.entries, &absence) {
            anyhow::bail!("{absence_date} already has logged entries in that range");
        }
        data.next_id += 1;
        data.absences.push(absence.clone());
        Ok(absence)
    })?;
    println!(
        "marked absent #{}: {}",
        absence.id,
        absence_summary(&absence)
    );
    Ok(())
}

fn cmd_absence_list() -> anyhow::Result<()> {
    let data = storage::load_entries()?;
    let mut absences: Vec<&Absence> = data.absences.iter().collect();
    absences.sort_by_key(|a| a.date);
    if absences.is_empty() {
        println!("no absences");
        return Ok(());
    }
    for a in absences {
        println!("#{:<4} {}", a.id, absence_summary(a));
    }
    Ok(())
}

fn cmd_absence_edit(
    id: u64,
    date: Option<NaiveDate>,
    range: Option<String>,
    whole_day: bool,
    reason: Option<String>,
) -> anyhow::Result<()> {
    let range = range
        .map(|r| parse::parse_range(&r))
        .transpose()
        .map_err(|e| anyhow::anyhow!(e))?;
    let updated = storage::with_entries(|data| {
        let idx = data
            .absences
            .iter()
            .position(|a| a.id == id)
            .ok_or_else(|| anyhow::anyhow!("no absence with id {id}"))?;

        let mut updated = data.absences[idx].clone();
        if let Some(date) = date {
            updated.date = date;
        }
        if let Some((start, end)) = range {
            updated.start = Some(start);
            updated.end = Some(end);
        }
        if whole_day {
            updated.start = None;
            updated.end = None;
        }
        if let Some(reason) = reason {
            updated.reason = Some(reason);
        }

        if calc::absence_date_conflicts(&data.absences, updated.date, Some(id)) {
            anyhow::bail!("{} is already marked absent", updated.date);
        }
        if calc::absence_overlaps_entries(&data.entries, &updated) {
            anyhow::bail!("{} already has logged entries in that range", updated.date);
        }

        data.absences[idx] = updated.clone();
        Ok(updated)
    })?;
    println!(
        "updated absence #{}: {}",
        updated.id,
        absence_summary(&updated)
    );
    Ok(())
}

fn cmd_absence_delete(id: u64) -> anyhow::Result<()> {
    storage::with_entries(|data| {
        let len_before = data.absences.len();
        data.absences.retain(|a| a.id != id);
        if data.absences.len() == len_before {
            anyhow::bail!("no absence with id {id}");
        }
        Ok(())
    })?;
    println!("deleted absence #{id}");
    Ok(())
}
