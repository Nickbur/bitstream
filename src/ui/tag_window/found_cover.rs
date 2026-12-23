//! The cover Find info brings (spec 6.1, BS45): the front cover of the
//! chosen match's release, for one track or for each row of the table. The
//! window loads them one after another and asks about each release once. Like
//! any found value, a cover fills an empty place at once and is offered where
//! there is one already.

use super::{CoverView, TagWindow};
use crate::lookup;
use crate::lookup::covers::{self, Cover, Error};
use crate::lookup::musicbrainz::Candidate;
use crate::tags::{self, CoverChange};
use crate::ui::picture::{self, Picture};
use gpui_kit::component::Sizable as _;
use gpui_kit::*;
use std::collections::HashMap;
use std::sync::Arc;

use super::super::theme::{ACCENT, MUTED, hsla};
use super::super::widgets::{button, checkbox};

/// The side of a found cover offered beside the track's own.
const OFFER_SIDE: f32 = 84.;

/// What a load brings back: the cover and its small picture, decoded on the
/// way, off the window's thread.
type Answer = Result<Option<(Arc<Cover>, Option<Picture>)>, Error>;

/// What is known of the cover of a match's release.
#[derive(Clone, Default)]
pub(super) enum FoundCover {
    /// The match names no release, or the load was cancelled.
    #[default]
    Unasked,
    /// The release whose cover waits for its turn or is on its way.
    Wanted(String),
    Ready {
        cover: Arc<Cover>,
        /// The small picture, as the window draws it.
        small: Option<Picture>,
    },
    /// The archive has none for the release.
    Missing,
    Failed {
        release: String,
        why: String,
    },
}

impl FoundCover {
    fn from_answer(release: &str, answer: Answer) -> FoundCover {
        match answer {
            Ok(Some((cover, small))) => FoundCover::Ready { cover, small },
            Ok(None) => FoundCover::Missing,
            Err(Error::Cancelled) => FoundCover::Unasked,
            Err(error) => FoundCover::Failed {
                release: release.to_string(),
                why: error.to_string(),
            },
        }
    }

    pub fn is_wanted(&self) -> bool {
        matches!(self, FoundCover::Wanted(_))
    }

    pub fn is_failed(&self) -> bool {
        matches!(self, FoundCover::Failed { .. })
    }

    /// A failed load is wanted again.
    pub fn retry(&mut self) {
        if let FoundCover::Failed { release, .. } = self {
            *self = FoundCover::Wanted(std::mem::take(release));
        }
    }

    /// What writing it does to a track that has `have`: it fills a track
    /// without a cover, and replaces another one only when `replace`.
    pub fn change_for(&self, have: Option<&tags::Cover>, replace: bool) -> CoverChange {
        match (self, have) {
            (FoundCover::Ready { cover, .. }, None) => CoverChange::Replace(cover.jpeg.clone()),
            (FoundCover::Ready { cover, .. }, Some(have)) if replace && have.data != cover.jpeg => {
                CoverChange::Replace(cover.jpeg.clone())
            }
            _ => CoverChange::Keep,
        }
    }
}

/// The covers a File info window loads.
pub(super) struct Covers {
    /// The Cover Art Archive; none where nothing may be asked.
    pub client: Option<Arc<dyn covers::Client>>,
    /// What the archive answered, by release: another match of the same
    /// release, or a match picked again, asks nothing.
    known: HashMap<String, FoundCover>,
    loading: bool,
    /// The chosen match's, for one track.
    found: FoundCover,
    /// What the window did to the cover before it took the found one; none
    /// while the found one isn't taken.
    before: Option<CoverChange>,
}

impl Covers {
    pub fn new(client: Option<Arc<dyn covers::Client>>) -> Covers {
        Covers {
            client,
            known: HashMap::new(),
            loading: false,
            found: FoundCover::Unasked,
            before: None,
        }
    }

    /// The cover in the window is no longer the found one: it was changed by
    /// hand, or saved.
    pub fn let_go(&mut self) {
        self.before = None;
    }

    /// No match's cover stands in the window any more.
    pub fn forget(&mut self) {
        self.found = FoundCover::Unasked;
        self.before = None;
    }

    #[cfg(test)]
    pub fn picture(&self) -> Option<Picture> {
        match &self.found {
            FoundCover::Ready { small, .. } => small.clone(),
            _ => None,
        }
    }
}

/// What stands beside the track's cover.
enum Beside {
    Nothing,
    Line(&'static str),
    /// The found cover filled an empty place.
    Filled,
    /// The found cover is another one than the track has.
    Offer {
        small: Option<Picture>,
        ticked: bool,
    },
    Failed(String),
}

impl TagWindow {
    /// The cover of a match: known already, or wanted from now on.
    pub(super) fn cover_of(&self, candidate: &Candidate) -> FoundCover {
        let release = candidate
            .release
            .as_ref()
            .and_then(|release| release.id.as_ref())
            .filter(|_| self.covers.client.is_some());
        let Some(release) = release else {
            return FoundCover::Unasked;
        };
        self.covers
            .known
            .get(release)
            .cloned()
            .unwrap_or_else(|| FoundCover::Wanted(release.clone()))
    }

    /// The chosen match's cover takes the place of the one before it.
    pub(super) fn pick_cover(&mut self, candidate: &Candidate, cx: &mut Context<Self>) {
        self.use_found_cover(false, cx);
        self.covers.found = self.cover_of(candidate);
        self.fill_cover(cx);
        self.load_covers(cx);
    }

    /// The found cover goes into an empty place at once, but not into one
    /// emptied by hand.
    fn fill_cover(&mut self, cx: &mut Context<Self>) {
        if self.cover_change == CoverChange::Keep && self.cover_view() == CoverView::None {
            self.use_found_cover(true, cx);
        }
    }

    /// Take the found cover, or go back to what was there before it.
    pub(super) fn use_found_cover(&mut self, on: bool, cx: &mut Context<Self>) {
        if !on {
            if let Some(before) = self.covers.before.take() {
                self.cover_change = before;
                self.cover_changed(cx);
            }
        } else if self.covers.before.is_none()
            && let FoundCover::Ready { cover, .. } = &self.covers.found
        {
            let taken = CoverChange::Replace(cover.jpeg.clone());
            self.covers.before = Some(std::mem::replace(&mut self.cover_change, taken));
            self.cover_changed(cx);
        }
        cx.notify();
    }

    /// The first release whose cover is wanted.
    fn next_wanted(&self) -> Option<String> {
        let rows = self.batch.iter().flat_map(|batch| &batch.rows);
        std::iter::once(&self.covers.found)
            .chain(rows.map(|row| &row.cover))
            .find_map(|cover| match cover {
                FoundCover::Wanted(release) => Some(release.clone()),
                _ => None,
            })
    }

    /// Load every wanted cover, one after another.
    pub(super) fn load_covers(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.covers.client.clone() else {
            return;
        };
        if self.covers.loading {
            return;
        }
        self.covers.loading = true;
        let (pause, closed) = (self.pacing.pause.clone(), self.closed.clone());
        cx.spawn(
            async move |this: WeakEntity<TagWindow>, cx: &mut AsyncApp| {
                loop {
                    let next = this.update(cx, |this, _| {
                        let next = this.next_wanted();
                        this.covers.loading = next.is_some();
                        next
                    });
                    let Ok(Some(release)) = next else {
                        break;
                    };
                    let (client, pause, asked) = (client.clone(), pause.clone(), release.clone());
                    let closed = closed.clone();
                    let answer = cx
                        .background_executor()
                        .spawn(async move {
                            let wait = lookup::cancellable(&closed, &*pause);
                            let found = covers::fetch(&*client, &asked, &closed, &wait)?;
                            Ok(found.map(|cover| {
                                let small = picture::decode(&cover.small, picture::LIST_PIXELS);
                                (cover, small)
                            }))
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| this.cover_arrived(&release, answer, cx));
                }
            },
        )
        .detach();
    }

    /// The archive answered about `release`: everything that waits for its
    /// cover has it.
    fn cover_arrived(&mut self, release: &str, answer: Answer, cx: &mut Context<Self>) {
        let arrived = FoundCover::from_answer(release, answer);
        if matches!(arrived, FoundCover::Ready { .. } | FoundCover::Missing) {
            self.covers
                .known
                .insert(release.to_string(), arrived.clone());
        }
        let waits =
            |cover: &FoundCover| matches!(cover, FoundCover::Wanted(known) if known == release);
        let rows = self.batch.iter_mut().flat_map(|batch| &mut batch.rows);
        for row in rows.filter(|row| waits(&row.cover)) {
            row.cover = arrived.clone();
        }
        if waits(&self.covers.found) {
            self.covers.found = arrived;
            self.fill_cover(cx);
        }
        cx.notify();
    }

    pub(super) fn retry_cover(&mut self, cx: &mut Context<Self>) {
        self.covers.found.retry();
        self.load_covers(cx);
        cx.notify();
    }

    fn beside_cover(&self) -> Beside {
        match &self.covers.found {
            FoundCover::Unasked => Beside::Nothing,
            FoundCover::Wanted(_) => Beside::Line("Loading the cover..."),
            FoundCover::Missing => {
                Beside::Line("The Cover Art Archive has no cover of this release")
            }
            FoundCover::Failed { why, .. } => Beside::Failed(why.clone()),
            FoundCover::Ready { cover, small } => {
                let offer = |ticked| Beside::Offer {
                    small: small.clone(),
                    ticked,
                };
                match &self.covers.before {
                    Some(before) if self.cover_view_after(before) == CoverView::None => {
                        Beside::Filled
                    }
                    Some(_) => offer(true),
                    None if self.cover_view() == CoverView::One(&cover.jpeg) => Beside::Nothing,
                    None => offer(false),
                }
            }
        }
    }

    /// Whether the found cover is offered beside the track's own.
    pub(super) fn is_cover_offered(&self) -> bool {
        matches!(self.beside_cover(), Beside::Offer { .. })
    }

    /// What Find info says about the cover, beside it.
    pub(super) fn found_cover_view(
        &self,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let u = move |units: f32| px(units * scale);
        let line = |text: String, color| {
            div()
                .text_size(u(11.))
                .text_color(hsla(color))
                .child(text)
                .into_any_element()
        };
        let column = || {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .items_start()
                .gap(u(6.))
        };
        let beside = match self.beside_cover() {
            Beside::Nothing => return None,
            Beside::Line(text) => column().child(line(text.to_string(), MUTED)),
            Beside::Filled => column().child(line("Found online".to_string(), ACCENT)),
            Beside::Offer { small, ticked } => {
                let view = cx.entity().downgrade();
                column()
                    .children(small.map(|small| {
                        img(small)
                            .flex_none()
                            .size(u(OFFER_SIDE))
                            .object_fit(ObjectFit::Contain)
                    }))
                    .child(
                        checkbox("tags-found-cover")
                            .checked(ticked)
                            .label("Found")
                            .on_click(move |on: &bool, _, app| {
                                let on = *on;
                                let _ = view.update(app, |this, cx| this.use_found_cover(on, cx));
                            }),
                    )
            }
            Beside::Failed(why) => column().child(line(why, MUTED)).child(
                button("tags-cover-again")
                    .label("Try again")
                    .xsmall()
                    .on_click(cx.listener(|this, _, _, cx| this.retry_cover(cx))),
            ),
        };
        Some(beside.into_any_element())
    }
}

#[cfg(test)]
impl TagWindow {
    /// What stands beside the cover: "nothing", the line, "filled",
    /// "offered", "taken", or why the load failed.
    pub(in crate::ui) fn found_cover(&self) -> String {
        match self.beside_cover() {
            Beside::Nothing => "nothing".to_string(),
            Beside::Line(text) => text.to_string(),
            Beside::Filled => "filled".to_string(),
            Beside::Offer { ticked: false, .. } => "offered".to_string(),
            Beside::Offer { ticked: true, .. } => "taken".to_string(),
            Beside::Failed(why) => why,
        }
    }

    pub(in crate::ui) fn tick_found_cover(&mut self, on: bool, cx: &mut Context<Self>) {
        self.use_found_cover(on, cx);
    }

    pub(in crate::ui) fn load_cover_again(&mut self, cx: &mut Context<Self>) {
        self.retry_cover(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::FoundCover;
    use crate::lookup::covers::Cover;
    use crate::tags::{self, CoverChange};
    use std::sync::Arc;

    #[test]
    fn a_found_cover_fills_a_track_without_one_and_replaces_only_when_told() {
        let found = FoundCover::Ready {
            cover: Arc::new(Cover {
                jpeg: vec![1, 2],
                small: vec![1],
            }),
            small: None,
        };
        let with = |data: &[u8]| tags::Cover {
            data: data.to_vec(),
            mime: "image/jpeg".into(),
        };
        let put = CoverChange::Replace(vec![1, 2]);
        assert_eq!(found.change_for(None, false), put);
        assert_eq!(
            found.change_for(Some(&with(&[9])), false),
            CoverChange::Keep
        );
        assert_eq!(found.change_for(Some(&with(&[9])), true), put);
        assert_eq!(
            found.change_for(Some(&with(&[1, 2])), true),
            CoverChange::Keep,
            "the same cover is not written again"
        );
        assert_eq!(
            FoundCover::Missing.change_for(None, true),
            CoverChange::Keep
        );
    }
}
