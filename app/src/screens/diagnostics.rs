//! The preview and the save picker share an immutable report, even while work continues.
use super::{
    back,
    settings::{actions, block},
};
use crate::{
    app::{Page, State, Ui},
    diagnostics,
};
use pinhole_design::{MARGIN, TOP_GAP, half, page_title, small};
use rune::{El, FileDialogOptions, ScrollSpec, Tx, col, row};
use rune_kit::NavigationStack;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct Preview {
    text: Arc<str>,
    offsets: Vec<usize>,
    page: usize,
    status: Option<&'static str>,
    busy: bool,
    generation: u64,
}

// Index the report once. Layout then only visits the visible page.
fn page_offsets(text: &str) -> Vec<usize> {
    let mut offsets = vec![0];
    for (index, (byte, _)) in text.match_indices('\n').enumerate() {
        if (index + 1).is_multiple_of(LINES) && byte + 1 < text.len() {
            offsets.push(byte + 1);
        }
    }
    offsets.push(text.len());
    offsets
}

impl Preview {
    pub(crate) fn close(&mut self) {
        *self = Self {
            generation: self.generation + 1,
            ..Self::default()
        };
    }
}

impl State {
    pub(crate) fn diagnostics(&mut self, tx: &mut Tx) {
        if *self.pages.top() != Page::Settings {
            return;
        }
        NavigationStack::push(&mut self.pages, Page::Diagnostics, tx);
        self.load_report(false);
    }

    fn load_report(&mut self, clear: bool) {
        let generation = self.preview.generation + 1;
        self.preview = Preview {
            generation,
            busy: true,
            status: Some("Preparing report…"),
            ..Preview::default()
        };
        let Some(handle) = self.diagnostic_handle.clone() else {
            return;
        };
        std::thread::spawn(move || {
            let result = diagnostics::report(clear)
                .map(|report| (page_offsets(&report), Arc::<str>::from(report)));
            handle.update(move |s, _| {
                let p = &mut s.preview;
                if p.generation != generation || *s.pages.top() != Page::Diagnostics {
                    return;
                }
                p.busy = false;
                match result {
                    Ok((offsets, report)) => {
                        p.offsets = offsets;
                        p.text = report;
                        p.status =
                            clear.then_some("History cleared. New events will appear next time.");
                    }
                    Err(_) => p.status = Some("Couldn’t open the report. Try again."),
                }
            });
        });
    }

    fn export_report(&mut self, tx: &mut Tx) {
        let report = self.preview.text.clone();
        let generation = self.preview.generation;
        let options = FileDialogOptions {
            file_name: Some("pinhole-diagnostics.txt".into()),
            filters: vec![("Text".into(), vec!["txt".into()])],
            ..Default::default()
        };
        tx.pick_save_file(options, move |s: &mut State, result, _| {
            if s.preview.generation != generation || *s.pages.top() != Page::Diagnostics {
                return;
            }
            let file = match result {
                Ok(Some(file)) => file,
                Ok(None) => return,
                Err(_) => {
                    s.preview.status = Some("Couldn’t open the file picker.");
                    return;
                }
            };
            let Some(handle) = s.diagnostic_handle.clone() else {
                return;
            };
            s.preview.busy = true;
            s.preview.status = Some("Saving report…");
            std::thread::spawn(move || {
                let ok = file.write_bytes(report.as_bytes()).is_ok();
                handle.update(move |s, _| {
                    if s.preview.generation == generation {
                        s.preview.busy = false;
                        s.preview.status = Some(if ok {
                            "Report saved."
                        } else {
                            "Couldn’t save the report. Try another location."
                        });
                    }
                });
            });
        });
    }
}
const LINES: usize = 32;
pub(crate) fn screen(s: &State, ui: &Ui) -> El {
    let t = &ui.theme;
    let p = &s.preview;
    let about = "Pinhole keeps up to 7 days of technical events on this phone (2 MB at most). \
                 Nothing is sent automatically. Review the report before sharing it.";
    let mut body = col()
        .w_full()
        .px(MARGIN)
        .gap(12.0)
        .grow(1.0)
        .min_h(0.0)
        .child(small(t, about))
        .children(p.status.map(|words| small(t, words).color(t.text)));
    if !p.busy {
        let save = half(t, "export-report", "Export report")
            .on_press(|s: &mut State, tx: &mut Tx| s.export_report(tx));
        let clear =
            half(t, "clear-history", "Clear history").on_press(|s: &mut State| s.load_report(true));
        if p.text.is_empty() {
            let retry =
                half(t, "retry-report", "Try again").on_press(|s: &mut State| s.load_report(false));
            body = body.child(actions(t, [retry, clear]));
        } else {
            body = body.child(actions(t, [save, clear]));
        }
    }
    if !p.text.is_empty() {
        let pages = p.offsets.len() - 1;
        if pages > 1 {
            let prev = half(t, "previous-report", "Previous")
                .on_press(|s: &mut State| s.preview.page = s.preview.page.saturating_sub(1));
            let next = half(t, "next-report", "Next").on_press(move |s: &mut State| {
                s.preview.page = (s.preview.page + 1).min(pages - 1)
            });
            body = body
                .child(small(t, format!("Page {} of {pages}", p.page + 1)))
                .child(actions(t, [prev, next]));
        }
        let lines = p.text[p.offsets[p.page]..p.offsets[p.page + 1]]
            .trim_end()
            .to_owned();
        body = body.child(
            col()
                .key(format!("report-{}-{}", p.generation, p.page))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(block(t, "preview").child(small(t, lines).color(t.text))),
        );
    }
    col()
        .w_full()
        .h_full()
        .gap(TOP_GAP)
        .pb(MARGIN)
        .child(row().w_full().child(back(t, "diagnostics", "Settings")))
        .child(page_title(t, "Diagnostics"))
        .child(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_pages_cover_the_exact_export() {
        for count in [1, LINES, LINES + 1, 2 * LINES, 2 * LINES + 1] {
            let text = "line · text\n".repeat(count);
            let offsets = page_offsets(&text);
            assert_eq!(offsets.len() - 1, count.div_ceil(LINES));
            let parts = offsets
                .windows(2)
                .map(|w| &text[w[0]..w[1]])
                .collect::<Vec<_>>();
            assert!(
                parts
                    .iter()
                    .all(|part| (1..=LINES).contains(&part.lines().count()))
            );
            assert_eq!(parts.concat(), text);
        }
    }
}
