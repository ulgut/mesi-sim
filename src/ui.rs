use crate::cache::L1Cache;
use crate::common::*;
use crate::l2cache::L2Cache;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, Paragraph};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn mesi_color(state: MesiState) -> Color {
    match state {
        MesiState::Modified => Color::Red,
        MesiState::Exclusive => Color::Blue,
        MesiState::Shared => Color::Green,
        MesiState::Invalid => Color::DarkGray,
    }
}

fn mesi_letter(state: MesiState) -> &'static str {
    match state {
        MesiState::Modified => "M",
        MesiState::Exclusive => "E",
        MesiState::Shared => "S",
        MesiState::Invalid => "I",
    }
}

pub struct CacheView {
    pub label: String,
    pub core_id: CoreId,
    pub cache: Arc<Mutex<L1Cache>>,
}

pub struct ClusterView {
    pub label: String,
    pub cluster_id: ClusterId,
    pub l1s: Vec<CacheView>,
    pub l2: Arc<Mutex<L2Cache>>,
}

/// Tracks which wires are active for the current step.
#[derive(Default, Clone)]
pub struct WireState {
    /// Core that initiated the transaction.
    pub active_core: Option<CoreId>,
    /// Cluster whose L2 is requesting on the bus.
    pub requesting_cluster: Option<ClusterId>,
    /// Clusters whose L2s are being snooped by the bus.
    pub snooped_clusters: Vec<ClusterId>,
}

pub struct AppState {
    pub clusters: Vec<ClusterView>,
    pub log: Arc<Mutex<Vec<String>>>,
    pub step: usize,
    pub total_steps: usize,
    pub playing: bool,
    pub tick_ms: u64,
    pub finished: bool,
    pub wires: WireState,
}

pub fn run_tui(
    state: &mut AppState,
    mut step_fn: impl FnMut(usize) -> WireState,
    mut reset_fn: impl FnMut(),
) -> std::io::Result<()> {
    let mut terminal = ratatui::init();
    let mut last_tick = Instant::now();

    loop {
        terminal.draw(|f| render(f, state))?;

        let timeout = if state.playing {
            Duration::from_millis(state.tick_ms).saturating_sub(last_tick.elapsed())
        } else {
            Duration::from_millis(100)
        };

        if event::poll(timeout)? {
            if let Event::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => break,
                    KeyCode::Char(' ') => {
                        if !state.finished && state.step < state.total_steps {
                            state.wires = step_fn(state.step);
                            state.step += 1;
                            if state.step >= state.total_steps {
                                state.finished = true;
                                state.playing = false;
                            }
                        }
                    }
                    KeyCode::Char('p') => {
                        state.playing = !state.playing;
                        last_tick = Instant::now();
                    }
                    KeyCode::Char('+') | KeyCode::Char('=') => {
                        if state.tick_ms > 200 {
                            state.tick_ms -= 200;
                        }
                    }
                    KeyCode::Char('-') => {
                        if state.tick_ms < 3000 {
                            state.tick_ms += 200;
                        }
                    }
                    KeyCode::Char('r') => {
                        reset_fn();
                        state.step = 0;
                        state.finished = false;
                        state.playing = false;
                        state.wires = WireState::default();
                        state.log.lock().unwrap().clear();
                    }
                    _ => {}
                }
            }
        }

        if state.playing && last_tick.elapsed() >= Duration::from_millis(state.tick_ms) {
            if !state.finished && state.step < state.total_steps {
                state.wires = step_fn(state.step);
                state.step += 1;
                if state.step >= state.total_steps {
                    state.finished = true;
                    state.playing = false;
                }
            }
            last_tick = Instant::now();
        }
    }

    ratatui::restore();
    Ok(())
}

// ─── Layout constants ───

const CORE_BOX_W: usize = 12;
const CORE_GAP: usize = 2;
const CLUSTER_GAP: usize = 6;

/// Compute the center column of each core and each cluster within the topology.
struct TopoLayout {
    /// (cluster_idx, core_local_idx) -> center column
    core_centers: Vec<Vec<usize>>,
    /// cluster_idx -> (left_col, right_col, center_col) of the L2 box
    cluster_boxes: Vec<(usize, usize, usize)>,
    /// Total width of the topology
    #[allow(dead_code)]
    total_width: usize,
}

fn compute_layout(clusters: &[ClusterView], available_width: usize) -> TopoLayout {
    let mut core_centers: Vec<Vec<usize>> = Vec::new();
    let mut cluster_boxes: Vec<(usize, usize, usize)> = Vec::new();
    let mut x: usize = 0;

    for (ci, cluster) in clusters.iter().enumerate() {
        let n = cluster.l1s.len();
        let mut centers = Vec::new();

        let cluster_left = x;
        for i in 0..n {
            let center = x + CORE_BOX_W / 2;
            centers.push(center);
            x += CORE_BOX_W;
            if i < n - 1 {
                x += CORE_GAP;
            }
        }
        let cluster_right = x;
        let cluster_center = (cluster_left + cluster_right) / 2;
        cluster_boxes.push((cluster_left, cluster_right, cluster_center));
        core_centers.push(centers);
        if ci < clusters.len() - 1 {
            x += CLUSTER_GAP;
        }
    }

    let content_width = x;
    let offset = if available_width > content_width {
        (available_width - content_width) / 2
    } else {
        1
    };

    // Shift everything by the centering offset.
    for centers in &mut core_centers {
        for c in centers.iter_mut() {
            *c += offset;
        }
    }
    for (left, right, center) in &mut cluster_boxes {
        *left += offset;
        *right += offset;
        *center += offset;
    }

    TopoLayout {
        core_centers,
        cluster_boxes,
        total_width: content_width + offset * 2,
    }
}

fn render(f: &mut Frame, state: &AppState) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // title bar
            Constraint::Min(16),   // topology diagram
            Constraint::Min(10),   // event log
            Constraint::Length(3), // controls
        ])
        .split(f.area());

    render_title(f, chunks[0], state);
    render_topology(f, chunks[1], state);
    render_log(f, chunks[2], state);
    render_controls(f, chunks[3]);
}

fn render_title(f: &mut Frame, area: Rect, state: &AppState) {
    let status = if state.finished {
        "DONE"
    } else if state.playing {
        "▶ PLAYING"
    } else {
        "⏸ PAUSED"
    };
    let title = Paragraph::new(format!(
        " MESI Cache Coherence Simulator  |  Step {}/{}  |  {}  |  Speed: {}ms",
        state.step, state.total_steps, status, state.tick_ms
    ))
    .style(
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    )
    .block(Block::default().borders(Borders::ALL));
    f.render_widget(title, area);
}

fn render_controls(f: &mut Frame, area: Rect) {
    let controls =
        Paragraph::new(" [Space] Step  [P] Play/Pause  [+/-] Speed  [R] Restart  [Q] Quit")
            .style(Style::default().fg(Color::DarkGray))
            .block(Block::default().borders(Borders::ALL).title("Controls"));
    f.render_widget(controls, area);
}

fn render_log(f: &mut Frame, area: Rect, state: &AppState) {
    let log = state.log.lock().unwrap();
    let visible_count = (area.height as usize).saturating_sub(2);
    let start = log.len().saturating_sub(visible_count);
    let items: Vec<ListItem> = log[start..]
        .iter()
        .map(|s| {
            let color = if s.starts_with("BUS") {
                Color::Yellow
            } else if s.starts_with("SNOOP") {
                Color::Magenta
            } else if s.starts_with("L1 HIT") || s.starts_with("L2 HIT") {
                Color::Green
            } else if s.starts_with("CACHE MISS") || s.starts_with("WRITE MISS") {
                Color::Red
            } else if s.starts_with("FILL") {
                Color::Cyan
            } else if s.starts_with("WRITE HIT") {
                Color::Green
            } else if s.starts_with("UPGRADE") {
                Color::LightBlue
            } else if s.starts_with("---") {
                Color::White
            } else {
                Color::DarkGray
            };
            ListItem::new(Span::styled(s.clone(), Style::default().fg(color)))
        })
        .collect();

    let list = List::new(items).block(Block::default().borders(Borders::ALL).title("Event Log"));
    f.render_widget(list, area);
}

fn render_topology(f: &mut Frame, area: Rect, state: &AppState) {
    let layout = compute_layout(&state.clusters, area.width as usize);
    let wires = &state.wires;

    let wire_color = Color::Yellow;
    let inactive_wire = Color::DarkGray;

    // We build the topology as a series of Lines (text rows).
    // Row 0: core box tops       ┌──Core 0──┐
    // Row 1: core L1 state       │  L1: E   │
    // Row 2: core L1 data        │  a0=100  │
    // Row 3: core box bottoms    └────┬─────┘
    // Row 4: wires core->L2           │
    // Row 5: L2 box tops         ┌───┴──────────┴───┐
    // Row 6: L2 label            │  L2 Cluster 0    │
    // Row 7: L2 state            │  a0:S a1:M       │
    // Row 8: L2 box bottoms      └────────┬─────────┘
    // Row 9: wires L2->bus                ║
    // Row 10: bus top             ════════╩══════════
    // Row 11: bus label                    BUS
    // Row 12: bus bottom          ═══════════════════

    let w = area.width as usize;
    let mut rows: Vec<Line> = Vec::new();

    // Helper: create a line of spaces, then overlay spans.
    // We'll build each row by composing spans.

    // --- Row 0: Core box tops ---
    rows.push(build_core_top_row(&layout, &state.clusters, w));

    // --- Row 1: Core L1 state ---
    rows.push(build_core_state_row(&layout, &state.clusters, w));

    // --- Row 2: Core L1 data ---
    rows.push(build_core_data_row(&layout, &state.clusters, w));

    // --- Row 3: Core box bottoms with connector ---
    rows.push(build_core_bottom_row(&layout, &state.clusters, w));

    // --- Rows 4-5: Wires core -> L2 (2 rows for thickness) ---
    rows.push(build_core_wires_row(
        &layout,
        &state.clusters,
        w,
        wires,
        wire_color,
        inactive_wire,
    ));
    rows.push(build_core_wires_row(
        &layout,
        &state.clusters,
        w,
        wires,
        wire_color,
        inactive_wire,
    ));

    // --- Row 6: L2 box top with connectors ---
    rows.push(build_l2_top_row(
        &layout,
        &state.clusters,
        w,
        wires,
        wire_color,
        inactive_wire,
    ));

    // --- Row 7: L2 label ---
    rows.push(build_l2_label_row(&layout, &state.clusters, w));

    // --- Row 8: L2 state ---
    rows.push(build_l2_state_row(&layout, &state.clusters, w));

    // --- Row 9: L2 bottom with connector ---
    rows.push(build_l2_bottom_row(&layout, &state.clusters, w));

    // --- Rows 10-11: Wires L2 -> bus (2 rows for thickness) ---
    rows.push(build_l2_bus_wires_row(
        &layout,
        &state.clusters,
        w,
        wires,
        wire_color,
        inactive_wire,
    ));
    rows.push(build_l2_bus_wires_row(
        &layout,
        &state.clusters,
        w,
        wires,
        wire_color,
        inactive_wire,
    ));

    // --- Rows 12-13: Bus ---
    rows.push(build_bus_row(&layout, w, wires, wire_color, inactive_wire));
    rows.push(build_bus_label_row(w));

    // --- Row 14: Wire bus -> memory ---
    rows.push(build_bus_mem_wire_row(w, wires, wire_color, inactive_wire));

    // --- Rows 15-16: Memory box ---
    rows.push(build_memory_row(w));

    let block = Block::default().borders(Borders::ALL).title("Topology");
    let inner = block.inner(area);
    f.render_widget(block, area);

    let para = Paragraph::new(rows);
    f.render_widget(para, inner);
}

// ─── Row builders ───

fn build_core_top_row(layout: &TopoLayout, clusters: &[ClusterView], w: usize) -> Line<'static> {
    let mut buf = vec![' '; w];
    for (ci, cluster) in clusters.iter().enumerate() {
        for (li, _) in cluster.l1s.iter().enumerate() {
            let center = layout.core_centers[ci][li];
            let left = center - CORE_BOX_W / 2;
            overlay(
                &mut buf,
                left,
                &format!("┌{:─^width$}┐", "", width = CORE_BOX_W - 2),
            );
        }
    }
    Line::from(Span::styled(
        buf.iter().collect::<String>(),
        Style::default().fg(Color::White),
    ))
}

fn build_core_state_row(layout: &TopoLayout, clusters: &[ClusterView], w: usize) -> Line<'static> {
    let mut buf = vec![' '; w];

    for (ci, cluster) in clusters.iter().enumerate() {
        for (li, cv) in cluster.l1s.iter().enumerate() {
            let center = layout.core_centers[ci][li];
            let left = center - CORE_BOX_W / 2;
            let label = format!(
                "│{:^width$}│",
                format!("Core {}", cv.core_id),
                width = CORE_BOX_W - 2
            );
            overlay(&mut buf, left, &label);
        }
    }

    Line::from(Span::styled(
        buf.iter().collect::<String>(),
        Style::default().fg(Color::White),
    ))
}

fn build_core_data_row(layout: &TopoLayout, clusters: &[ClusterView], w: usize) -> Line<'static> {
    // This row shows L1 state with color.
    let mut pieces: Vec<(usize, usize, String, Color)> = Vec::new(); // (start, end, text, color)
    let mut buf = vec![' '; w];

    for (ci, cluster) in clusters.iter().enumerate() {
        for (li, cv) in cluster.l1s.iter().enumerate() {
            let center = layout.core_centers[ci][li];
            let left = center - CORE_BOX_W / 2;
            let cache = cv.cache.lock().unwrap();

            let active = cache.active_lines();
            let inner = if active.is_empty() {
                "  empty   ".into()
            } else {
                let parts: Vec<String> = active
                    .iter()
                    .take(2)
                    .map(|l| format!("{}:{}", l.tag, mesi_letter(l.state)))
                    .collect();
                format!("{:^width$}", parts.join(" "), width = CORE_BOX_W - 2)
            };

            overlay(&mut buf, left, &format!("│{}│", inner));

            // Record colored segments for MESI letters
            for line in active.iter().take(2) {
                let letter = mesi_letter(line.state);
                let search = format!(":{}", letter);
                let inner_str = format!("│{}│", inner);
                if let Some(pos) = inner_str.find(&search) {
                    pieces.push((
                        left + pos + 1,
                        left + pos + 1 + letter.len(),
                        letter.to_string(),
                        mesi_color(line.state),
                    ));
                }
            }
        }
    }

    // Build spans with coloring
    build_colored_line(&buf, &pieces, w)
}

fn build_core_bottom_row(layout: &TopoLayout, clusters: &[ClusterView], w: usize) -> Line<'static> {
    let mut buf = vec![' '; w];
    for (ci, cluster) in clusters.iter().enumerate() {
        for (li, _) in cluster.l1s.iter().enumerate() {
            let center = layout.core_centers[ci][li];
            let left = center - CORE_BOX_W / 2;
            let mut bottom: Vec<char> = format!("└{:─^width$}┘", "", width = CORE_BOX_W - 2)
                .chars()
                .collect();
            // Put connector at center
            let connector_pos = CORE_BOX_W / 2;
            bottom[connector_pos] = '┬';
            let s: String = bottom.iter().collect();
            overlay(&mut buf, left, &s);
        }
    }
    Line::from(Span::styled(
        buf.iter().collect::<String>(),
        Style::default().fg(Color::White),
    ))
}

fn build_core_wires_row(
    layout: &TopoLayout,
    clusters: &[ClusterView],
    w: usize,
    wires: &WireState,
    active_color: Color,
    inactive_color: Color,
) -> Line<'static> {
    let mut pieces: Vec<(usize, usize, String, Color)> = Vec::new();
    let mut buf = vec![' '; w];

    for (ci, cluster) in clusters.iter().enumerate() {
        for (li, cv) in cluster.l1s.iter().enumerate() {
            let center = layout.core_centers[ci][li];
            let is_active = wires.active_core == Some(cv.core_id)
                || wires.snooped_clusters.contains(&cluster.cluster_id);
            let color = if is_active {
                active_color
            } else {
                inactive_color
            };
            let left = center.saturating_sub(1);
            overlay(&mut buf, left, "███");
            pieces.push((left, left + 3, "███".into(), color));
        }
    }

    build_colored_line(&buf, &pieces, w)
}

#[allow(clippy::too_many_arguments)]
fn build_l2_top_row(
    layout: &TopoLayout,
    clusters: &[ClusterView],
    w: usize,
    wires: &WireState,
    active_color: Color,
    _inactive_color: Color,
) -> Line<'static> {
    let mut buf = vec![' '; w];
    let mut pieces: Vec<(usize, usize, String, Color)> = Vec::new();

    for (ci, cluster) in clusters.iter().enumerate() {
        let (left, right, _) = layout.cluster_boxes[ci];
        let box_w = right - left;
        let top: String = format!("┌{:─^width$}┐", "", width = box_w - 2);
        let mut chars: Vec<char> = top.chars().collect();

        // Add connectors where core wires come in
        for (li, cv) in cluster.l1s.iter().enumerate() {
            let core_center = layout.core_centers[ci][li];
            let rel = core_center - left;
            if rel < chars.len() {
                chars[rel] = '┴';
            }
            let is_active = wires.active_core == Some(cv.core_id)
                || wires.snooped_clusters.contains(&cluster.cluster_id);
            if is_active {
                pieces.push((core_center, core_center + 1, "┴".into(), active_color));
            }
        }

        let s: String = chars.iter().collect();
        overlay(&mut buf, left, &s);
    }

    build_colored_line_with_default(&buf, &pieces, w, Color::White)
}

fn build_l2_label_row(layout: &TopoLayout, clusters: &[ClusterView], w: usize) -> Line<'static> {
    let mut buf = vec![' '; w];
    for (ci, cluster) in clusters.iter().enumerate() {
        let (left, right, _) = layout.cluster_boxes[ci];
        let box_w = right - left;
        let label = format!("│{:^width$}│", cluster.label, width = box_w - 2);
        overlay(&mut buf, left, &label);
    }
    Line::from(Span::styled(
        buf.iter().collect::<String>(),
        Style::default().fg(Color::White),
    ))
}

fn build_l2_state_row(layout: &TopoLayout, clusters: &[ClusterView], w: usize) -> Line<'static> {
    let mut buf = vec![' '; w];
    let mut pieces: Vec<(usize, usize, String, Color)> = Vec::new();

    for (ci, cluster) in clusters.iter().enumerate() {
        let (left, right, _) = layout.cluster_boxes[ci];
        let box_w = right - left;
        let l2 = cluster.l2.lock().unwrap();
        let active = l2.active_lines();

        let parts: Vec<String> = active
            .iter()
            .take(4)
            .map(|l| format!("{}:{}", l.tag, mesi_letter(l.state)))
            .collect();
        let inner = if parts.is_empty() {
            "empty".into()
        } else {
            parts.join(" ")
        };

        let content = format!("│{:^width$}│", inner, width = box_w - 2);
        overlay(&mut buf, left, &content);

        // Color the MESI letters
        for line in active.iter().take(4) {
            let letter = mesi_letter(line.state);
            let search = format!("{}:{}", line.tag, letter);
            let content_str = format!("{:^width$}", inner, width = box_w - 2);
            if let Some(pos) = content_str.find(&search) {
                let abs_pos = left + 1 + pos + search.len() - letter.len();
                pieces.push((
                    abs_pos,
                    abs_pos + letter.len(),
                    letter.to_string(),
                    mesi_color(line.state),
                ));
            }
        }
    }

    build_colored_line(&buf, &pieces, w)
}

fn build_l2_bottom_row(layout: &TopoLayout, clusters: &[ClusterView], w: usize) -> Line<'static> {
    let mut buf = vec![' '; w];
    for (ci, _cluster) in clusters.iter().enumerate() {
        let (left, right, center) = layout.cluster_boxes[ci];
        let box_w = right - left;
        let mut bottom: Vec<char> = format!("└{:─^width$}┘", "", width = box_w - 2)
            .chars()
            .collect();
        let rel = center - left;
        if rel < bottom.len() {
            bottom[rel] = '┬';
        }
        let s: String = bottom.iter().collect();
        overlay(&mut buf, left, &s);
    }
    Line::from(Span::styled(
        buf.iter().collect::<String>(),
        Style::default().fg(Color::White),
    ))
}

fn build_l2_bus_wires_row(
    layout: &TopoLayout,
    clusters: &[ClusterView],
    w: usize,
    wires: &WireState,
    active_color: Color,
    inactive_color: Color,
) -> Line<'static> {
    let mut buf = vec![' '; w];
    let mut pieces: Vec<(usize, usize, String, Color)> = Vec::new();

    for (ci, cluster) in clusters.iter().enumerate() {
        let (_, _, center) = layout.cluster_boxes[ci];
        let is_active = wires.requesting_cluster == Some(cluster.cluster_id)
            || wires.snooped_clusters.contains(&cluster.cluster_id);
        let color = if is_active {
            active_color
        } else {
            inactive_color
        };
        let left = center.saturating_sub(1);
        overlay(&mut buf, left, "███");
        pieces.push((left, left + 3, "███".into(), color));
    }

    build_colored_line(&buf, &pieces, w)
}

fn build_bus_row(
    layout: &TopoLayout,
    w: usize,
    wires: &WireState,
    active_color: Color,
    dim_color: Color,
) -> Line<'static> {
    let mut buf = vec!['═'; w];
    buf[0] = ' ';
    buf[1] = ' ';
    if w > 2 {
        buf[w - 1] = ' ';
    }

    for (ci, _) in layout.cluster_boxes.iter().enumerate() {
        let (_, _, center) = layout.cluster_boxes[ci];
        buf[center] = '╩';
    }

    let bus_active = wires.requesting_cluster.is_some() || !wires.snooped_clusters.is_empty();
    let color = if bus_active { active_color } else { dim_color };

    Line::from(Span::styled(
        buf.iter().collect::<String>(),
        Style::default().fg(color),
    ))
}

fn build_bus_label_row(w: usize) -> Line<'static> {
    let label = "BUS";
    let pad = (w.saturating_sub(label.len())) / 2;
    Line::from(Span::styled(
        format!("{:>pad$}{}{}", "", label, "", pad = pad),
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
    ))
}

fn build_bus_mem_wire_row(
    w: usize,
    wires: &WireState,
    active_color: Color,
    inactive_color: Color,
) -> Line<'static> {
    let center = w / 2;
    let mut buf = vec![' '; w];
    let left = center.saturating_sub(1);
    overlay(&mut buf, left, "███");

    let bus_active = wires.requesting_cluster.is_some() || !wires.snooped_clusters.is_empty();
    let color = if bus_active {
        active_color
    } else {
        inactive_color
    };

    let pieces = vec![(left, left + 3, "███".into(), color)];
    build_colored_line(&buf, &pieces, w)
}

fn build_memory_row(w: usize) -> Line<'static> {
    let label = "[ MEMORY ]";
    let pad = (w.saturating_sub(label.len())) / 2;
    Line::from(Span::styled(
        format!("{:>pad$}{}{}", "", label, "", pad = pad),
        Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD),
    ))
}

// ─── Helpers ───

fn overlay(buf: &mut [char], start: usize, s: &str) {
    for (i, ch) in s.chars().enumerate() {
        if start + i < buf.len() {
            buf[start + i] = ch;
        }
    }
}

/// Build a Line with specific colored segments overlaid on a base buffer.
fn build_colored_line(
    buf: &[char],
    pieces: &[(usize, usize, String, Color)],
    _w: usize,
) -> Line<'static> {
    build_colored_line_with_default(buf, pieces, _w, Color::White)
}

fn build_colored_line_with_default(
    buf: &[char],
    pieces: &[(usize, usize, String, Color)],
    _w: usize,
    default_color: Color,
) -> Line<'static> {
    if pieces.is_empty() {
        return Line::from(Span::styled(
            buf.iter().collect::<String>(),
            Style::default().fg(default_color),
        ));
    }

    // Sort pieces by start position.
    let mut sorted = pieces.to_vec();
    sorted.sort_by_key(|(start, _, _, _)| *start);

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut pos = 0;

    for (start, end, text, color) in &sorted {
        if *start > pos {
            spans.push(Span::styled(
                buf[pos..*start].iter().collect::<String>(),
                Style::default().fg(default_color),
            ));
        }
        spans.push(Span::styled(
            text.clone(),
            Style::default().fg(*color).add_modifier(Modifier::BOLD),
        ));
        pos = *end;
    }

    if pos < buf.len() {
        spans.push(Span::styled(
            buf[pos..].iter().collect::<String>(),
            Style::default().fg(default_color),
        ));
    }

    Line::from(spans)
}
