//! Width-aware rendering and physical-line scrolling for model and skill selectors.

use super::*;

// Identifiers use physical terminal lines.
pub(super) fn model_lines(row: &Row, selected: bool, width: usize) -> Vec<TextLine<'static>> {
    use unicode_segmentation::UnicodeSegmentation;
    let prefix = if selected {
        format!("{} ", g().prompt)
    } else {
        "  ".into()
    };
    let prefix_w = prefix.width();
    let room = width.saturating_sub(prefix_w).max(1);
    let base = row.label_style.unwrap_or_else(styles::fg);
    let base = if selected { base.bold() } else { base };
    let marks: std::collections::HashSet<usize> = row.marks.iter().copied().collect();
    let mut chunks: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    let mut used = 0usize;
    let mut char_index = 0usize;
    for grapheme in row.label.graphemes(true) {
        let count = grapheme.chars().count();
        let marked = (char_index..char_index + count).any(|i| marks.contains(&i));
        char_index += count;
        let safe: String = grapheme
            .chars()
            .flat_map(|c| {
                if c.is_control() {
                    c.escape_default().to_string().chars().collect::<Vec<_>>()
                } else {
                    vec![c]
                }
            })
            .collect();
        let style = if marked { styles::brand().bold() } else { base };
        // Escaped controls may be longer than a single line; split only their printable escape.
        let pieces: Vec<&str> = if safe.width() > room {
            safe.graphemes(true).collect()
        } else {
            vec![safe.as_str()]
        };
        for piece in pieces {
            let cells = piece.width();
            if used > 0 && used.saturating_add(cells) > room {
                chunks.push(Vec::new());
                used = 0;
            }
            chunks
                .last_mut()
                .unwrap()
                .push(Span::styled(piece.to_owned(), style));
            used = used.saturating_add(cells);
        }
    }
    let mut lines = Vec::new();
    for (i, chunk) in chunks.into_iter().enumerate() {
        let mut spans = vec![Span::styled(
            if i == 0 {
                prefix.clone()
            } else {
                " ".repeat(prefix_w)
            },
            styles::brand().bold(),
        )];
        spans.extend(chunk);
        let used: usize = spans.iter().map(|s| s.content.as_ref().width()).sum();
        pad_to(&mut spans, used, width);
        let mut line = TextLine::from(spans);
        if selected {
            line = line.style(styles::selected_row());
        }
        lines.push(indent(line));
    }
    // Metadata never competes with the identifier's width. It may be abbreviated.
    if !row.desc.is_empty() || !row.meta.is_empty() {
        let clean = |s: &str| {
            s.chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>()
        };
        let meta = clean(&row.meta);
        let desc = clean(&row.desc);
        let meta_width = meta.width().min(room);
        let gap = if !desc.is_empty() && meta_width > 0 {
            2
        } else {
            0
        };
        let desc_width = room.saturating_sub(meta_width + gap);
        let mut spans = vec![Span::raw(" ".repeat(prefix_w))];
        if desc_width >= 3 {
            spans.push(Span::styled(fit(&desc, desc_width), styles::muted()));
        }
        if meta_width >= 3 {
            let used: usize = spans.iter().map(|s| s.content.as_ref().width()).sum();
            pad_to(&mut spans, used, width.saturating_sub(meta_width));
            spans.push(Span::styled(
                fit(&meta, meta_width),
                row.meta_style.unwrap_or_else(styles::faint),
            ));
        }
        let used: usize = spans.iter().map(|s| s.content.as_ref().width()).sum();
        pad_to(&mut spans, used, width);
        let mut line = TextLine::from(spans);
        if selected {
            line = line.style(styles::selected_row());
        }
        lines.push(indent(line));
    }
    lines
}

// A selected row always gets priority. Render only nearby rows, not the whole catalog.
pub(super) fn model_body(
    view: &View,
    picker: &crate::picker::Picker,
    width: usize,
    cap: usize,
) -> (Vec<TextLine<'static>>, usize, usize) {
    let rows: Vec<&Row> = view.rows().collect();
    if rows.is_empty() {
        return (Vec::new(), 0, 0);
    }
    let selected = view.selected.min(rows.len() - 1);
    let selected_lines = model_lines(rows[selected], true, width);
    let h = selected_lines.len();
    let offset = picker.model_viewport(selected, h, cap);
    if h > cap {
        return (
            selected_lines.into_iter().skip(offset).take(cap).collect(),
            1,
            rows.len() - 1,
        );
    }
    let mut remaining = cap - h;
    let mut before: Vec<Vec<TextLine<'static>>> = Vec::new();
    let mut after = Vec::new();
    let mut first = selected;
    let mut last = selected + 1;
    // Prefer some preceding context, then fill below, then use any remaining space above.
    while first > 0 {
        let lines = model_lines(rows[first - 1], false, width);
        if lines.len() > remaining
            || lines.len() > cap / 3 - before.iter().map(Vec::len).sum::<usize>().min(cap / 3)
        {
            break;
        }
        remaining -= lines.len();
        first -= 1;
        before.push(lines);
    }
    while last < rows.len() {
        let lines = model_lines(rows[last], false, width);
        if lines.len() > remaining {
            break;
        }
        remaining -= lines.len();
        last += 1;
        after.push(lines);
    }
    while first > 0 {
        let lines = model_lines(rows[first - 1], false, width);
        if lines.len() > remaining {
            break;
        }
        remaining -= lines.len();
        first -= 1;
        before.push(lines);
    }
    let mut body: Vec<_> = before.into_iter().rev().flatten().collect();
    body.extend(selected_lines);
    body.extend(after.into_iter().flatten());
    (body, last - first, rows.len() - (last - first))
}

// Skill names get the entire label column, including continuation lines.
fn is_skill(row: &Row) -> bool {
    row.meta == "skill"
}

pub(crate) fn has_skills(view: &View) -> bool {
    view.rows().any(is_skill)
}

pub(super) fn skill_item_lines(
    item: &Item,
    selected: bool,
    width: usize,
    label_w: usize,
    meta_w: usize,
) -> Vec<TextLine<'static>> {
    match item {
        Item::Header(text) => vec![indent(TextLine::from(Span::styled(
            text.to_uppercase(),
            styles::muted().add_modifier(Modifier::BOLD),
        )))],
        Item::Row(row) if is_skill(row) => model_lines(row, selected, width),
        Item::Row(row) => vec![indent(row_line(row, selected, width, label_w, meta_w))],
    }
}

// The normal list keeps its existing column budget. Skill labels bypass that budget only.
fn skill_compact_columns(view: &View, width: usize) -> (usize, usize) {
    let label_w = view
        .rows()
        .filter(|r| !is_skill(r))
        .map(|r| r.label.width())
        .max()
        .unwrap_or(0)
        .min(14)
        .min(width / 2)
        .max(4);
    let meta_w = view
        .rows()
        .filter(|r| !is_skill(r))
        .map(|r| r.meta.width())
        .max()
        .unwrap_or(0)
        .min(width / 3);
    (label_w, meta_w)
}

pub(crate) fn skill_desired_height(view: &View, outer_width: u16, target_inner: usize) -> u16 {
    let width = (outer_width as usize).saturating_sub(2 + PAD * 2).max(1);
    let (label_w, meta_w) = skill_compact_columns(view, width);
    let chrome = view.head_rows() + view.foot_rows();
    let mut total = 0usize;
    let mut selected_height = 1usize;
    let mut logical = 0usize;
    for item in &view.items {
        let selected = matches!(item, Item::Row(_)) && logical == view.selected;
        let height = skill_item_lines(item, selected, width, label_w, meta_w).len();
        total = total.saturating_add(height);
        if selected {
            selected_height = height;
        }
        if matches!(item, Item::Row(_)) {
            logical += 1;
        }
    }
    let cap = target_inner.max(selected_height.saturating_add(chrome));
    (total
        .max(1)
        .saturating_add(chrome)
        .min(cap)
        .saturating_add(2))
    .min(u16::MAX as usize) as u16
}

// Mixed lists include category headers; headers never count as selectable entries.
pub(super) fn skill_body(
    view: &View,
    scroll: &crate::commands::SkillScroll,
    width: usize,
    cap: usize,
) -> (Vec<TextLine<'static>>, usize, usize) {
    let row_count = view.rows().count();
    if row_count == 0 {
        return (Vec::new(), 0, 0);
    }
    let selected = view.selected.min(row_count - 1);
    let selected_item = view
        .items
        .iter()
        .enumerate()
        .filter(|(_, i)| matches!(i, Item::Row(_)))
        .nth(selected)
        .map(|(i, _)| i)
        .unwrap();
    let (label_w, meta_w) = skill_compact_columns(view, width);
    let lines = |index: usize| {
        skill_item_lines(
            &view.items[index],
            index == selected_item,
            width,
            label_w,
            meta_w,
        )
    };
    let chosen = lines(selected_item);
    let label = match &view.items[selected_item] {
        Item::Row(r) => &r.label,
        _ => unreachable!(),
    };
    let offset = scroll.viewport(selected, label, chosen.len(), cap);
    if chosen.len() > cap {
        return (
            chosen.into_iter().skip(offset).take(cap).collect(),
            1,
            row_count - 1,
        );
    }
    let mut remaining = cap - chosen.len();
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut first = selected_item;
    let mut last = selected_item + 1;
    let mut preceding_budget = remaining / 2;
    // Keep the active category heading when possible, even with a one-line remaining budget.
    if first > 0 && remaining > 0 && matches!(view.items.get(first - 1), Some(Item::Header(_))) {
        first -= 1;
        before.push(lines(first));
        remaining -= 1;
        preceding_budget = preceding_budget.saturating_sub(1);
    }
    while first > 0 {
        let chunk = lines(first - 1);
        if chunk.len() > remaining || chunk.len() > preceding_budget {
            break;
        }
        remaining -= chunk.len();
        preceding_budget -= chunk.len();
        first -= 1;
        before.push(chunk);
    }
    while last < view.items.len() {
        let chunk = lines(last);
        if chunk.len() > remaining {
            break;
        }
        // Do not show a dangling category heading if its first row will not fit.
        if matches!(&view.items[last], Item::Header(_))
            && last + 1 < view.items.len()
            && chunk.len() + lines(last + 1).len() > remaining
        {
            break;
        }
        remaining -= chunk.len();
        last += 1;
        after.push(chunk);
    }
    while first > 0 {
        let chunk = lines(first - 1);
        if chunk.len() > remaining {
            break;
        }
        remaining -= chunk.len();
        first -= 1;
        before.push(chunk);
    }
    let mut body: Vec<_> = before.into_iter().rev().flatten().collect();
    body.extend(chosen);
    body.extend(after.into_iter().flatten());
    let visible = view.items[first..last]
        .iter()
        .filter(|i| matches!(i, Item::Row(_)))
        .count();
    (body, visible, row_count - visible)
}
