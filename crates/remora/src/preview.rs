//! The last lines of a terminal, wrapped to a tile on which its miniature would be too
//! small to read (#182).

use std::collections::VecDeque;

/// A cell of the screen, as row and column.
pub type At = (u16, u16);

/// One line of a preview: which cell of the screen stands at each place. None is a blank
/// put in front of the second and later pieces of an indented line.
pub type Line = Vec<Option<At>>;

/// A cell on its way into a line: where it is, its character, and how many columns wide.
#[derive(Clone, Copy)]
struct Cell {
    at: At,
    c: char,
    wide: usize,
}

/// The last lines of `screen`, at most `down` of them, each at most `across` columns wide.
/// A longer line goes on below, broken between words; one that is a rule or a border is
/// cut instead. Blank lines in a row become one, and none stands at either end. The line
/// with the `cursor` goes on up to it. An agent's input box at the bottom is left out
/// while nothing is typed in it: on a small tile it would be all there is to see.
pub fn tail(screen: &vt100::Screen, across: usize, down: usize, cursor: Option<At>) -> Vec<Line> {
    let (rows, cols) = (screen.size().0.get(), screen.size().1.get());
    let across = across.max(2);
    let mut out: VecDeque<Line> = VecDeque::new();
    // From the bottom, until the tile is full. A blank line waits until one stands above it.
    let mut blank = false;
    let mut end = above_empty_input(screen, rows, cols);
    while end > 0 && out.len() < down {
        // A line the terminal itself wrapped is one line.
        let mut first = end - 1;
        while first > 0 && screen.row_wrapped(first - 1) {
            first -= 1;
        }
        let line = line(screen, first..end, cols, cursor);
        end = first;
        if line.is_empty() {
            blank = !out.is_empty();
            continue;
        }
        if std::mem::take(&mut blank) {
            out.push_front(Line::new());
        }
        for piece in wrap(line, across, cursor).into_iter().rev() {
            out.push_front(piece);
        }
    }
    let mut lines: Vec<Line> = out.into();
    lines.drain(..lines.len().saturating_sub(down));
    let start = lines.iter().take_while(|l| l.is_empty()).count();
    lines.drain(..start);
    lines
}

/// Where the lines worth showing end: above an agent's input box at the bottom of the
/// screen (a prompt between two rules, and the few lines of hints under it) while nothing
/// is typed in it, else after the last row. A dim text in the box is a suggestion of the
/// program, not the user's, also when a cursor the program draws itself (one inverted
/// cell) stands on its first letter. Never leaves nothing to show.
fn above_empty_input(screen: &vt100::Screen, rows: u16, cols: u16) -> u16 {
    let row = |r: u16| line(screen, r..r + 1, cols, None);
    let Some(last) = (0..rows).rev().find(|r| !row(*r).is_empty()) else {
        return rows;
    };
    let rule = |r: &u16| is_rule(&row(*r)) && width(&row(*r)) * 2 > usize::from(cols);
    let up = |from: u16, most: u16| (from.saturating_sub(most)..=from).rev();
    let Some(under) = up(last, HINT_ROWS).find(rule) else {
        return rows;
    };
    let Some(over) = under
        .checked_sub(1)
        .and_then(|r| up(r, INPUT_ROWS).find(rule))
    else {
        return rows;
    };
    // A cursor that shows below the box belongs to a shell: the agent has quit, and what
    // stands there is the shell's, not hints. An agent hides it or has it in the box.
    if !screen.hide_cursor() && screen.cursor_position().0 > under {
        return rows;
    }
    let cell = |c: &Cell| screen.cell(c.at.0, c.at.1);
    let dim = |c: &Cell| cell(c).is_some_and(vt100::Cell::dim);
    let marked = |c: &Cell| cell(c).is_some_and(vt100::Cell::inverse);
    let inside: Vec<Cell> = (over + 1..under)
        .flat_map(row)
        .filter(|c| !c.c.is_whitespace() && !matches!(c.c, '|' | '\u{2502}' | '\u{2503}'))
        .collect();
    let suggested =
        |i: usize, c: &Cell| dim(c) || (marked(c) && inside.get(i + 1).is_some_and(dim));
    let text: String = inside
        .iter()
        .enumerate()
        .filter(|(i, c)| !suggested(*i, c))
        .map(|(_, c)| c.c)
        .collect();
    let empty = matches!(text.as_str(), ">" | "\u{276f}" | "\u{203a}");
    match empty && (0..over).any(|r| !row(r).is_empty()) {
        true => over,
        false => rows,
    }
}

/// How many rows may stand under an input box (hints, a status line, agents at work in the
/// background), and how many rows it may have.
const HINT_ROWS: u16 = 16;
const INPUT_ROWS: u16 = 4;

/// The cells of some rows as one line, without the blanks at its end.
fn line(
    screen: &vt100::Screen,
    rows: std::ops::Range<u16>,
    cols: u16,
    cursor: Option<At>,
) -> Vec<Cell> {
    let mut line = Vec::new();
    let mut used = 0;
    for row in rows {
        for col in 0..cols {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let c = cell.contents().chars().next().unwrap_or(' ');
            line.push(Cell {
                at: (row, col),
                c,
                wide: if cell.is_wide() { 2 } else { 1 },
            });
            if !c.is_whitespace() || cursor == Some((row, col)) {
                used = line.len();
            }
        }
    }
    line.truncate(used);
    line
}

/// A line in pieces of at most `across` columns.
fn wrap(mut line: Vec<Cell>, across: usize, cursor: Option<At>) -> Vec<Line> {
    if width(&line) <= across {
        return vec![line.iter().map(|c| Some(c.at)).collect()];
    }
    if is_rule(&line) {
        line.truncate(fits(&line, across));
        return vec![line.iter().map(|c| Some(c.at)).collect()];
    }
    let shown = |c: &Cell| !c.c.is_whitespace() || cursor == Some(c.at);
    // The right side of a frame would stand on a line of its own.
    if let [.., before, last] = line[..] {
        if before.c.is_whitespace() && matches!(last.c, '|' | '\u{2502}' | '\u{2503}') {
            line.pop();
            line.truncate(line.iter().rposition(shown).map_or(0, |i| i + 1));
        }
    }
    let indent = line.iter().take_while(|c| c.c.is_whitespace()).count();
    let indent = indent.min(across / 3);
    let mut pieces = Vec::new();
    let mut rest = &line[..];
    while !rest.is_empty() {
        let before = if pieces.is_empty() { 0 } else { indent };
        let room = fits(rest, across - before);
        // After the last blank that fits, unless that leaves half the line empty: then the
        // word is cut, as a long path or address has to be.
        let cut = if room == rest.len() || rest[room].c.is_whitespace() {
            room
        } else {
            rest[..room]
                .iter()
                .rposition(|c| c.c.is_whitespace())
                .filter(|i| *i > room / 2)
                .unwrap_or(room)
        };
        let piece = &rest[..cut];
        let text = piece.iter().rposition(shown);
        // Nothing but blanks: the gap before what stands at the right end of a line.
        if let Some(last) = text {
            let mut out: Line = vec![None; before];
            out.extend(piece[..=last].iter().map(|c| Some(c.at)));
            pieces.push(out);
        }
        rest = &rest[cut..];
        let gap = rest.iter().take_while(|c| c.c.is_whitespace()).count();
        // A cursor that stands behind the text is all that is left: it stays in sight.
        if gap == rest.len() {
            if let (Some(c), Some(line)) = (rest.last(), pieces.last_mut()) {
                if line.len() < across {
                    line.push(Some(c.at));
                }
            }
            break;
        }
        rest = &rest[gap..];
    }
    pieces
}

fn width(line: &[Cell]) -> usize {
    line.iter().map(|c| c.wide).sum()
}

/// How many cells of `line` fit into `across` columns: at least one, so wrapping goes on.
fn fits(line: &[Cell], across: usize) -> usize {
    let mut used = 0;
    let n = line
        .iter()
        .take_while(|c| {
            used += c.wide;
            used <= across
        })
        .count();
    n.max(1).min(line.len())
}

/// Whether most of a line is one character over and over: a rule or a border. Wrapped, it
/// would fill the tile and say nothing.
fn is_rule(line: &[Cell]) -> bool {
    let (mut best, mut run) = (0, 0);
    for (i, cell) in line.iter().enumerate() {
        let same = i > 0 && line[i - 1].c == cell.c;
        run = if cell.c.is_whitespace() {
            0
        } else if same {
            run + 1
        } else {
            1
        };
        best = best.max(run);
    }
    best * 2 > line.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(cols: u16, rows: u16, text: &str) -> vt100::Parser {
        let mut p = vt100::Parser::new(rows.try_into().unwrap(), cols.try_into().unwrap(), 100);
        p.process(text.replace('\n', "\r\n").as_bytes());
        p
    }

    fn read(p: &vt100::Parser, across: usize, down: usize) -> Vec<String> {
        words(p, tail(p.screen(), across, down, None))
    }

    fn words(p: &vt100::Parser, lines: Vec<Line>) -> Vec<String> {
        let text = |at: &Option<At>| {
            at.and_then(|(row, col)| p.screen().cell(row, col))
                .map(|c| c.contents().to_string())
                .filter(|c| !c.is_empty())
                .unwrap_or_else(|| " ".into())
        };
        lines.iter().map(|l| l.iter().map(text).collect()).collect()
    }

    #[test]
    fn the_last_lines_wrap_between_words_and_fit_the_tile() {
        let p = screen(
            60,
            10,
            "> why?\n\nThe totals were wrong because the tax came after the voucher.\n\n\n\nok",
        );
        assert_eq!(
            read(&p, 24, 20),
            [
                "> why?",
                "",
                "The totals were wrong",
                "because the tax came",
                "after the voucher.",
                "",
                "ok"
            ]
        );
        // Full: the lines before are left out, and none starts with a blank one.
        assert_eq!(read(&p, 24, 3), ["after the voucher.", "", "ok"]);
        assert_eq!(read(&p, 24, 2), ["ok"]);
        assert_eq!(read(&p, 24, 0), Vec::<String>::new());
    }

    #[test]
    fn what_the_terminal_wrapped_is_one_line_again() {
        // 61 characters in 30 columns: the terminal broke it in the middle of words.
        let p = screen(
            30,
            8,
            "The list now comes in pages of fifty, and the old way works.",
        );
        assert_eq!(
            read(&p, 40, 9),
            [
                "The list now comes in pages of fifty,",
                "and the old way works."
            ]
        );
    }

    #[test]
    fn rules_are_cut_and_frames_lose_their_right_side() {
        let rule = "\u{2500}".repeat(60);
        let p = screen(60, 8, &format!("{rule}\n> go on\n{rule}"));
        let cut = "\u{2500}".repeat(20);
        assert_eq!(read(&p, 20, 9), [cut.as_str(), "> go on", cut.as_str()]);
        let framed = format!("\u{2502} welcome back{}\u{2502}", " ".repeat(45));
        let p = screen(60, 8, &framed);
        assert_eq!(read(&p, 20, 9), ["\u{2502} welcome back"]);
    }

    #[test]
    fn an_empty_input_box_is_left_out_and_one_with_text_stays() {
        let rule = "\u{2500}".repeat(60);
        let ask = |typed: &str| {
            format!("\x1b[?25lDone, the tests pass.\n\n{rule}\n{typed}\n{rule}\n  ? for shortcuts")
        };
        for empty in [
            ">",
            "\u{276f}\u{a0}",
            "> \x1b[2mTry \"fix the tests\"\x1b[m",
            // The program's own cursor: on a blank, on the first letter of a suggestion,
            // on its first word of one letter.
            "> \x1b[7m \x1b[27m",
            "> \x1b[7mT\x1b[27m\x1b[2mry \"fix the tests\"\x1b[m",
            "\u{276f}\u{a0}\x1b[7mI\x1b[27m\x1b[2m would fix the tests\x1b[m",
        ] {
            let p = screen(60, 12, &ask(empty));
            assert_eq!(read(&p, 30, 9), ["Done, the tests pass."], "{empty:?}");
        }
        let p = screen(60, 12, &ask("> and now the docs"));
        assert!(read(&p, 30, 9).contains(&"> and now the docs".to_string()));
        // Typed: one letter under the cursor, the cursor within a text, and a text the
        // program would complete.
        for typed in [
            "> \x1b[7mT\x1b[27m",
            "> \x1b[7mT\x1b[27mry",
            "> f\x1b[7mi\x1b[27m\x1b[2mx the tests\x1b[m",
        ] {
            let p = screen(60, 12, &ask(typed));
            assert!(read(&p, 30, 9).len() > 1, "{typed:?}");
        }
        // Many rows under the box do not push the answer out of the tile.
        let below = "\n  agent at work".repeat(9);
        let p = screen(60, 24, &(ask(">") + &below));
        assert_eq!(read(&p, 30, 4), ["Done, the tests pass."]);
        // The agent has quit and its box still stands there: the shell's lines show.
        let p = screen(
            60,
            24,
            &(ask(">") + "\x1b[?25h\n$ make test\n41 passed\n$ "),
        );
        assert_eq!(read(&p, 30, 3), ["$ make test", "41 passed", "$"]);
        // The older box, with a frame around it.
        let (top, bottom) = ("\u{2500}".repeat(58), "\u{2500}".repeat(58));
        let framed = format!(
            "Done.\n\u{256d}{top}\u{256e}\n\u{2502} >{}\u{2502}\n\u{2570}{bottom}\u{256f}",
            " ".repeat(56)
        );
        assert_eq!(read(&screen(60, 12, &framed), 30, 9), ["Done."]);
        // Nothing above it: better the box than nothing.
        let alone = format!("{rule}\n>\n{rule}");
        assert_eq!(read(&screen(60, 12, &alone), 30, 9).len(), 3);
        // A choice between two rules is no input box.
        let choice = format!("Go on?\n{rule}\n> 1. Yes\n  2. No\n{rule}");
        assert_eq!(read(&screen(60, 12, &choice), 30, 9).len(), 5);
    }

    #[test]
    fn an_indent_goes_on_below_and_the_right_end_of_a_line_follows_it() {
        let p = screen(
            60,
            8,
            "    a line that stands a little to the right of others",
        );
        assert_eq!(
            read(&p, 24, 9),
            [
                "    a line that stands a",
                "    little to the right",
                "    of others"
            ]
        );
        let p = screen(60, 8, &format!("ready{}3 left", " ".repeat(45)));
        assert_eq!(read(&p, 20, 9), ["ready", "3 left"]);
    }

    #[test]
    fn a_long_word_is_cut_and_wide_characters_take_two_columns() {
        let p = screen(60, 8, "http://localhost:3000/orders");
        assert_eq!(read(&p, 10, 9), ["http://loc", "alhost:300", "0/orders"]);
        let p = screen(60, 8, "\u{65e5}\u{672c}\u{8a9e}\u{65e5}\u{672c}");
        assert_eq!(
            read(&p, 5, 9),
            ["\u{65e5}\u{672c}", "\u{8a9e}\u{65e5}", "\u{672c}"]
        );
    }

    #[test]
    fn the_cursor_behind_a_prompt_stays_in_sight() {
        let p = screen(60, 8, "~/src $ ");
        let at = p.screen().cursor_position();
        let last = |across| {
            let lines = tail(p.screen(), across, 9, Some(at));
            lines.last().unwrap().last().copied().flatten()
        };
        assert_eq!(last(20), Some(at));
        assert_eq!(tail(p.screen(), 20, 9, None)[0].len(), 7);
        // Just too narrow for it: the blank before it gives way.
        assert_eq!(last(8), Some(at));
        // In a framed line too, far from its right side.
        let framed = format!("\u{2502} > go{}\u{2502}\x1b[1;7H", " ".repeat(52));
        let p = screen(60, 8, &framed);
        let at = p.screen().cursor_position();
        let lines = tail(p.screen(), 20, 9, Some(at));
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].last(), Some(&Some(at)));
    }

    #[test]
    fn an_empty_screen_and_a_tile_of_no_size_do_no_harm() {
        let p = screen(60, 8, "");
        assert!(read(&p, 20, 9).is_empty());
        let p = screen(4, 1, "\u{65e5}\u{672c}");
        assert_eq!(read(&p, 0, 1).len(), 1);
    }
}
