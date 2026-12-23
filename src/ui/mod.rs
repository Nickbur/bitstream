//! The player window: one window of stacked sections under the player's own
//! title strip (spec 2). The entity is declared here so every section can
//! reach its state; each part lives in its own file and adds an
//! `impl Player` block.
//!
//! The layout is drawn for one width (spec BS4), so every position is a
//! constant in design units, multiplied by the window scale.

pub mod app;
pub mod card;
mod confirm;
pub mod controls;
pub mod display;
pub mod equalizer;
pub mod from_outside;
pub mod integration;
pub mod live;
pub mod picture;
pub mod platform;
pub mod play_state;
pub mod playlist_ops;
pub mod playlist_view;
pub mod settings_window;
pub mod sevenseg;
pub mod tag_window;
pub mod theme;
pub mod title_bar;
pub mod transport;
pub mod vis_menu;
pub mod volume;
mod widgets;
#[cfg(test)]
mod window_tests;

use crate::audio::Engine;
use crate::eq::{self, Equalizer};
use crate::media::TrackMeta;
use crate::playlist::scan::Progress;
use crate::playlist::{Advance, Entry, Location, Playlist, Span};
use crate::settings::Settings;
use crate::vis::{Analyzer, Bars};
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyWindowHandle, Entity, FocusHandle, Pixels, Size, UniformListScrollHandle, WeakEntity, px,
    size,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Design units: the window at 100%.
pub mod layout {
    /// The window's fixed width (spec BS4).
    pub const WIDTH: f32 = 450.;
    pub const STRIP_HEIGHT: f32 = 24.;
    pub const MAIN_HEIGHT: f32 = 162.;
    /// The equalizer section (spec BS27); the playlist's height is a setting.
    pub const EQUALIZER_HEIGHT: f32 = 120.;
    /// Where the equalizer and the playlist start: right under the main
    /// section. With both shown, the equalizer covers the playlist's top
    /// (spec 2, BS35).
    pub const SECTIONS_TOP: f32 = STRIP_HEIGHT + MAIN_HEIGHT;

    /// A rectangle in the main section: x, y, width, height.
    pub type Rect = (f32, f32, f32, f32);

    /// The left glass: the play state icon, the clock and the visualization.
    pub const LEFT_GLASS: Rect = (10., 8., 168., 82.);
    /// Inside the left glass. The play state icon's 16 grid stands right
    /// before the clock, its shapes as tall as a digit's upper half (spec 3,
    /// BS35; passport, "Play state icon").
    pub const PLAY_STATE: Rect = (8., 7., 16., 16.);
    pub const CLOCK: (f32, f32) = (26., 9.);
    pub const VIS: Rect = (8., 38., 152., 36.);
    /// The right glass: the scrolling title and the stream info.
    pub const RIGHT_GLASS: Rect = (186., 8., 254., 52.);
    /// Inside the right glass.
    pub const TITLE: Rect = (10., 7., 234., 20.);
    /// It reaches closer to the edge than the title: its items need the room.
    pub const INFO: Rect = (10., 31., 240., 14.);
    /// Under the right glass: the volume wedge takes the room the EQ and PL
    /// buttons left (16 bars 8 wide with gaps of 3), the balance scale sits
    /// at the right edge (spec 3, BS35).
    pub const VOLUME: Rect = (186., 68., 173., 22.);
    pub const BALANCE: Rect = (376., 68., 64., 22.);
    pub const SEEK: Rect = (10., 100., 430., 12.);
    /// The transport row.
    pub const BUTTONS_Y: f32 = 123.;
    pub const BUTTON: (f32, f32) = (30., 26.);
    pub const PREVIOUS_X: f32 = 10.;
    pub const OPEN_X: f32 = 176.;
    /// Shuffle and Repeat: icon buttons like the transport's (spec 3, BS32),
    /// a group gap after Open.
    pub const SHUFFLE_X: f32 = 214.;
    pub const REPEAT_X: f32 = 246.;
    /// EQ and PL: text buttons the transport's size at the row's right end,
    /// where the logo was (spec 3, BS35).
    pub const EQ_TOGGLE_X: f32 = 378.;
    pub const PL_TOGGLE_X: f32 = 410.;

    /// Segment rows of the visualization: 2 units of light, 1 of gap.
    pub const ROW_PITCH: f32 = 3.;
    pub const SEGMENT_HEIGHT: f32 = 2.;
    /// Thick bands: 6 units wide with a 2-unit gap; thin: 2 with 1.
    pub const THICK: (f32, f32) = (6., 2.);
    pub const THIN: (f32, f32) = (2., 1.);

    /// The playlist section, from its top edge. Its sides line up with the
    /// main section's glasses.
    pub const PL_X: f32 = 10.;
    pub const PL_WIDTH: f32 = 430.;
    /// The search or address row, when shown, and the list's top under it.
    pub const PL_BAR: Rect = (10., 8., 430., 22.);
    pub const PL_LIST_TOP: f32 = 8.;
    pub const PL_LIST_TOP_WITH_BAR: f32 = 36.;
    /// The list ends this far above the section's bottom; the button row
    /// sits under it.
    pub const PL_LIST_BOTTOM: f32 = 38.;
    pub const PL_BUTTONS_FROM_BOTTOM: f32 = 30.;
    pub const PL_BUTTON_HEIGHT: f32 = 22.;
    /// The playlist's text buttons (passport, "Icons"), left to right: label
    /// and width. Search, the sixth (spec 6, BS37), took 4 units of padding
    /// from each of the others, so the bottom line keeps its room.
    pub const PL_BUTTONS: [(&str, f32); 6] = [
        ("Add", 36.),
        ("Remove", 54.),
        ("Select", 46.),
        ("Sort", 38.),
        ("List", 34.),
        ("Search", 50.),
    ];
    pub const PL_BUTTON_GAP: f32 = 4.;
    /// One row of the list.
    pub const PL_ROW_HEIGHT: f32 = 18.;
    /// The strips along the playlist's bottom edge and the window's top edge
    /// that stretch the playlist.
    pub const PL_GRIP: f32 = 6.;

    /// The equalizer section, from its top edge.
    pub const EQ_ON: Rect = (10., 8., 34., 20.);
    pub const EQ_AUTO: Rect = (48., 8., 44., 20.);
    pub const EQ_GRAPH: Rect = (100., 8., 272., 20.);
    pub const EQ_PRESETS: Rect = (376., 8., 64., 20.);
    /// The preamp slider, the dB scale beside it, the first band's slider
    /// and the step between bands.
    pub const EQ_PREAMP_X: f32 = 22.;
    pub const EQ_SCALE: Rect = (48., 36., 40., 62.);
    pub const EQ_BAND_X: f32 = 110.;
    pub const EQ_BAND_STEP: f32 = 33.;
    /// The sliders' top and height, the labels' top and height.
    pub const EQ_SLIDER_TOP: f32 = 36.;
    pub const EQ_SLIDER_HEIGHT: f32 = 62.;
    pub const EQ_SLIDER_WIDTH: f32 = 14.;
    pub const EQ_LABEL_TOP: f32 = 101.;
    pub const EQ_LABEL_HEIGHT: f32 = 12.;
}

/// What the pointer is dragging.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drag {
    /// The seek bar, at this fraction of the track.
    Seek(f32),
    Volume,
    Balance,
    /// An equalizer slider.
    Equalizer(eq::Slider),
    /// The playlist's bottom edge: where the pointer pressed it, in window
    /// pixels, and the height then, in design units.
    BottomEdge {
        from: f32,
        height: f32,
    },
    /// The window's top edge, which stretches the playlist too and keeps the
    /// window's bottom in place: where the pointer pressed it, in screen
    /// pixels counted down, since the window moves under it, and the
    /// playlist's height then, in design units.
    TopEdge {
        from: f32,
        height: f32,
    },
}

/// The row at the top of a section that takes typed text: the search (J),
/// an internet radio address (Ctrl+L), or a name for an equalizer preset.
#[derive(Clone, Debug, PartialEq)]
pub enum Bar {
    Search,
    Url,
    /// Save the curve as a new preset, or rename the preset named here.
    PresetName(Option<String>),
}

/// Files being added: how far reading their tags has got, and since when,
/// so a quick add shows no progress at all (unslop 5.8).
pub struct Adding {
    pub progress: Arc<Progress>,
    pub since: Instant,
}

/// How far a station's connection is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Connecting,
    Reconnecting,
}

/// The track the engine has: what the display shows. It stays when its
/// entry is taken out of the playlist while it plays.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: u64,
    pub location: Location,
    pub meta: TrackMeta,
    pub span: Option<Span>,
    /// The song's place in a file that holds several (spec 6).
    pub song: Option<u32>,
}

impl Track {
    pub fn of(entry: &Entry) -> Track {
        Track {
            id: entry.id(),
            location: entry.location.clone(),
            meta: entry.meta.clone(),
            span: entry.span,
            song: entry.song,
        }
    }

    pub fn name(&self) -> String {
        crate::format::track_name(&self.meta, &self.fallback())
    }

    /// What the track is called without a title tag.
    pub fn fallback(&self) -> String {
        crate::playlist::fallback_name(&self.location, self.span, self.song)
    }

    /// Where the track starts in its file: inside an album file for a CUE
    /// track.
    pub fn start(&self) -> f64 {
        self.span.map_or(0., |span| span.start)
    }

    pub fn key(&self) -> String {
        crate::playlist::track_key(&self.location, self.span, self.song)
    }

    /// What the engine plays for it: the file, the song of a file that
    /// holds several, or the station, the part of the file a CUE track is,
    /// and the playlist entry's id as its token.
    pub fn for_engine(&self) -> crate::audio::Track {
        use crate::audio::{Input, Range};
        crate::audio::Track {
            input: match (&self.location, self.song) {
                (Location::File(path), Some(song)) => Input::Song(path.clone(), song),
                (Location::File(path), None) => Input::File(path.clone()),
                (Location::Url(url), _) => Input::Stream(url.clone()),
            },
            range: Range {
                start: self.start(),
                end: self.span.and_then(|span| span.end),
            },
            token: self.id,
        }
    }
}

/// An edit that waits for its file to be let go.
pub(crate) struct PendingTags {
    pub(crate) id: u64,
    pub(crate) path: PathBuf,
    pub(crate) edit: crate::tags::Edit,
    /// Writes that found the file in use once the player had let it go.
    pub(crate) tries: u32,
    /// The next try waits until then.
    pub(crate) not_before: Option<Instant>,
}

/// The whole window's state. Sections read it; listeners change it.
pub struct Player {
    pub(crate) settings: Settings,
    pub(crate) settings_path: PathBuf,
    /// The data folder: Settings, About opens it for the log.
    pub(crate) data_dir: PathBuf,
    /// The player's own window: the Settings window changes Always on top
    /// and the scale through it.
    pub(crate) window_handle: Option<AnyWindowHandle>,
    /// The Settings window while it is open (spec 11).
    pub(crate) settings_window: Option<AnyWindowHandle>,
    /// The window moved: its position is saved a moment after it stops.
    pub(crate) moved: Option<Instant>,
    /// Where the track and position are kept for the next launch (spec 9),
    /// and when they were last written.
    pub(crate) resume_path: PathBuf,
    pub(crate) resume_saved: Instant,
    pub(crate) focus_handle: FocusHandle,
    /// Whether the tray icon exists: without it there is no way back to a
    /// hidden window, so Close quits instead.
    pub(crate) has_tray: bool,
    /// The left button went down on the title strip and the next move starts
    /// moving the window (macOS; Windows moves it through the hit test).
    pub(crate) strip_pressed: bool,

    pub(crate) engine: Engine,
    pub(crate) playlist: Playlist,
    pub(crate) playlist_path: PathBuf,
    pub(crate) playlist_writer: crate::playlist::store::Writer,
    /// When the playlist last changed, until it is saved.
    pub(crate) playlist_changed: Option<Instant>,
    /// The track the engine has.
    pub(crate) track: Option<Track>,
    /// How the track came: a track that ends on its own moves past a file
    /// that fails; one the user picked stays with its error.
    pub(crate) track_came: Advance,
    /// Tracks in a row that failed on their own, so a list of nothing but
    /// broken files stops after one round.
    pub(crate) failures: usize,
    /// A file that couldn't be played: its line replaces the title until
    /// another track plays.
    pub(crate) error: Option<String>,
    /// What the station playing named last (its ICY title, spec 3).
    pub(crate) stream_title: Option<String>,
    /// A station being connected, or connected again after it dropped: the
    /// title says so until its sound comes.
    pub(crate) link: Option<Link>,
    /// How often and when each track played, and how much of the current one
    /// was heard; a station isn't counted (spec 9, BS61).
    pub(crate) plays: crate::plays::Plays,
    pub(crate) plays_path: PathBuf,
    pub(crate) listening: Option<crate::plays::Listening>,
    /// The track the engine was given and has neither opened nor refused.
    pub(crate) loading: Option<from_outside::Loading>,
    /// The track the engine was last told comes next, so it is told again
    /// only when that changes; none until it is told after a track starts.
    pub(crate) next_sent: Option<Option<crate::audio::Track>>,
    /// Shuffle's draw for the track after the current one: the same for the
    /// look ahead and for the real move, so the track opened ahead is the
    /// one that plays.
    pub(crate) shuffle_draw: u64,

    /// The playlist rows shown: every entry, or the search's matches.
    pub(crate) view: Vec<usize>,
    pub(crate) list_scroll: UniformListScrollHandle,
    /// The typing row shown, if any, and its fields.
    pub(crate) bar: Option<Bar>,
    pub(crate) search_input: Entity<InputState>,
    pub(crate) url_input: Entity<InputState>,
    pub(crate) name_input: Entity<InputState>,
    /// The File info window while it is open (spec 6.1).
    pub(crate) tag_window: Option<(AnyWindowHandle, WeakEntity<tag_window::TagWindow>)>,
    /// Files being added: how far reading their tags has got.
    pub(crate) adding: Option<Adding>,
    /// Reads the tags of added tracks in the background (BS49), and what it
    /// has read that waits to be put into the rows.
    pub(crate) reader: crate::playlist::reader::Reader,
    pub(crate) read_buffer: Vec<(u64, crate::playlist::reader::Songs)>,
    pub(crate) read_throttle: crate::playlist::reader::Throttle,
    /// The most tracks that were unread at once in this run of reading, for
    /// the bottom line's "n of m".
    pub(crate) read_total: usize,
    /// How far the reading is: done and total, while it runs.
    pub(crate) reading: Option<(usize, usize)>,
    /// The reader's queue is made again: the list or what is in sight
    /// changed.
    pub(crate) reader_dirty: bool,
    pub(crate) reader_view: Vec<usize>,
    /// A line about something that went wrong away from playback (a folder
    /// with no audio, a playlist file that couldn't be saved): it takes the
    /// title's place in `danger` until it runs out.
    pub(crate) notice: Option<(String, Instant)>,
    /// Lines about data files found unusable at start, waiting for the title.
    pub(crate) start_notices: std::collections::VecDeque<String>,

    pub(crate) eq: Equalizer,
    pub(crate) eq_path: PathBuf,
    /// The equalizer's switch and curve the engine was last told, so a
    /// change from any control reaches the sound.
    pub(crate) eq_sent: Option<(bool, eq::Curve)>,

    pub(crate) analyzer: Analyzer,
    pub(crate) bars: Bars,
    /// The latest samples, refilled from the engine every frame.
    pub(crate) samples: Vec<f32>,
    /// When the previous frame was drawn, for the bars' falloff and the
    /// title's scroll.
    pub(crate) last_frame: Option<Instant>,
    /// The same for the title, which draws apart from the visualization.
    pub(crate) last_title_frame: Option<Instant>,
    /// The window is hidden or minimized: nothing of it is drawn each
    /// frame, set by the main loop (BS47).
    pub(crate) out_of_sight: bool,
    /// The track about to start was picked by hand in the list (BS50): the
    /// list shows it where it is instead of centring it.
    pub(crate) hand_pick: bool,
    /// The playing track's cover in the title glass, decoded once per track
    /// (BS53): its id and the pictures, none for a track without one.
    pub(crate) title_cover: Option<(u64, Option<picture::TitleCover>)>,
    /// The track whose cover is being read.
    pub(crate) title_cover_loading: Option<u64>,
    /// The pointer rests on the cover: its preview shows.
    pub(crate) cover_hover: bool,
    /// The name the window has in the taskbar now (BS54).
    pub(crate) window_title: String,
    /// The network and the rate limit Find info uses; none: MusicBrainz
    /// over HTTPS. A test puts its own here.
    pub(crate) lookup_client: Option<std::sync::Arc<dyn crate::lookup::musicbrainz::Client>>,
    pub(crate) lookup_pacing: Option<crate::lookup::musicbrainz::Pacing>,
    /// Recognising by sound (AcoustID); none: the real one, unless a test
    /// gave MusicBrainz a stand-in, which then means no recognition.
    pub(crate) lookup_sound: Option<crate::lookup::Sound>,
    /// The covers Find info loads (the Cover Art Archive), on the same terms.
    pub(crate) lookup_covers: Option<std::sync::Arc<dyn crate::lookup::covers::Client>>,
    /// The place the last seek asked for, shown until the engine's position
    /// is from after it (BS51).
    pub(crate) seek_hold: Option<transport::SeekHold>,
    /// Opens folders in the file manager; the tests put their own here so
    /// no window opens on the screen.
    pub(crate) reveal: fn(&[crate::playlist::Reveal]),
    /// The home folder the guide for AI agents goes into; a test gives its
    /// own (spec 8.1).
    pub(crate) home: Option<PathBuf>,
    /// What "find-info" found from outside, numbered from 1 for "set-tags
    /// --found" (spec 8.1); kept until the player quits.
    pub(crate) found: Vec<crate::lookup::musicbrainz::Candidate>,
    /// Where "update" asks from outside: the release feed; a test puts its
    /// own server here.
    pub(crate) update_feed: crate::update::Feed,
    /// The newer version the check at launch found (spec 12): Settings,
    /// About opens with it, ready to install.
    pub(crate) update_found: Option<crate::update::Available>,
    /// Moves files to the Recycle Bin; the tests put their own here, so
    /// nothing of theirs lands in the user's bin.
    pub(crate) to_bin: fn(&[PathBuf]) -> anyhow::Result<()>,
    /// Files on their way to the bin: none of them is opened ahead.
    pub(crate) binning: Vec<PathBuf>,
    /// Writes one file's tags; a test puts its own here.
    pub(crate) write_tags: crate::tags::Writer,
    /// Ends the program: a test counts it instead.
    pub(crate) quit_app: fn(&mut gpui_kit::App),
    /// Edits of files that were playing when Save came: written when the
    /// player lets go of them (spec 6.1, BS45).
    pub(crate) pending_tags: Vec<PendingTags>,
    pub(crate) tags_retry_at: Option<Instant>,
    /// When the main section last drew the position.
    pub(crate) position_drawn: Option<Instant>,
    /// The parts that draw on their own (BS47): see `live`.
    pub(crate) left_view: Entity<live::PlayerPiece>,
    pub(crate) right_view: Entity<live::PlayerPiece>,
    pub(crate) main_view: Entity<live::PlayerPiece>,
    pub(crate) playlist_view: Entity<live::PlayerPiece>,
    /// The question open over the playlist: the keys and the rows wait for
    /// its answer.
    question: Option<confirm::Asked>,
    /// The engine's status at the last tick.
    pub(crate) status_seen: crate::audio::Status,
    /// What the wheel has turned on the volume short of a step, in notches.
    pub(crate) wheel: f32,
    /// When the one timer of what moves draws next (`live`), and whether a
    /// row's name is among it.
    pub(crate) next_draw: Option<Instant>,
    pub(crate) row_moves: bool,
    /// How far the scrolling title has moved, in design units, and whether
    /// it moves: only a title too long for its box does.
    pub(crate) title_offset: f32,
    pub(crate) title_scrolling: bool,
    /// The slider being dragged, and a readout that stays a moment after.
    pub(crate) drag: Option<Drag>,
    pub(crate) readout: Option<(String, Instant)>,
    /// A refusal of typed text (an address, a preset name): its line, when
    /// it came and how long it stays, which its first draw sets from its
    /// width (spec 3, BS31).
    pub(crate) refusal: Option<(String, Instant, Duration)>,
    /// Until when a notice or a refusal holds still before it scrolls.
    pub(crate) title_hold: Option<Instant>,
    /// The row under the pointer, whose long name scrolls once the pointer
    /// stops (spec 6, BS32).
    pub(crate) row_pointer: Option<playlist_view::RowPointer>,
    /// Whether the system asks for reduced motion (passport, "Motion").
    pub(crate) reduce_motion: bool,
    /// Reads that setting from the system; a test puts its own here, so the
    /// machine it runs on doesn't decide whether the title moves.
    pub(crate) read_reduce_motion: fn() -> bool,
    /// When the window opened: the paused clock blinks on this beat.
    pub(crate) epoch: Instant,
    /// Previous or Next was pressed: the play state icon shows it for a
    /// moment from then (spec 3, BS35).
    pub(crate) skip_shown: Option<(play_state::Skip, Instant)>,
    /// The bitrate of the second heard, read about once a second while a
    /// compressed file plays, with the track it belongs to (spec 3).
    pub(crate) live_kbps: Option<(u64, u32)>,
    pub(crate) live_read: Option<Instant>,
}

impl Player {
    /// The window scale as a factor.
    pub(crate) fn scale(&self) -> f32 {
        f32::from(self.settings.scale) / 100.
    }

    /// A length in design units at the current scale.
    pub(crate) fn u(&self, units: f32) -> Pixels {
        px(units * self.scale())
    }

    /// The window's size with the sections now shown.
    pub(crate) fn window_size(&self) -> Size<Pixels> {
        window_size(&self.settings)
    }

    /// Write the settings after a change. A failure is logged: the player
    /// keeps working with the settings it has.
    pub(crate) fn save_settings(&self) {
        if let Err(e) = self.settings.save(&self.settings_path) {
            log::warn!("cannot save the settings: {e:#}");
        }
    }
}

/// The window's size for `settings`, at the chosen scale: the strip and the
/// main section, then the playlist when it shows, which the equalizer opens
/// over without growing the window; else the equalizer when it shows (spec
/// 2, BS35).
pub fn window_size(settings: &Settings) -> Size<Pixels> {
    let scale = f32::from(settings.scale) / 100.;
    let mut height = layout::SECTIONS_TOP;
    if settings.show_playlist {
        height += settings.playlist_height;
    } else if settings.show_equalizer {
        height += layout::EQUALIZER_HEIGHT;
    }
    size(px(layout::WIDTH * scale), px(height * scale))
}

/// How much of the playlist's top the equalizer covers, in design units:
/// its whole height while both show (spec 2, BS35), else nothing. While a
/// typing row (the search or the address) is open on a playlist too short
/// to show the row and one row of the list under the equalizer, the
/// equalizer steps aside until the row closes, so what is typed and what it
/// finds can be seen (BS37). The window keeps its height either way.
pub fn playlist_covered(settings: &Settings, typing: bool) -> f32 {
    use layout::{EQUALIZER_HEIGHT, PL_LIST_BOTTOM, PL_LIST_TOP_WITH_BAR, PL_ROW_HEIGHT};
    if !(settings.show_equalizer && settings.show_playlist) {
        return 0.;
    }
    let room = settings.playlist_height - EQUALIZER_HEIGHT;
    if typing && room < PL_LIST_TOP_WITH_BAR + PL_ROW_HEIGHT + PL_LIST_BOTTOM {
        0.
    } else {
        EQUALIZER_HEIGHT
    }
}

#[cfg(test)]
mod tests {
    use super::layout::*;
    use super::*;

    fn inside(outer: Rect, inner: Rect) -> bool {
        inner.0 >= 0.
            && inner.1 >= 0.
            && inner.0 + inner.2 <= outer.2
            && inner.1 + inner.3 <= outer.3
    }

    #[test]
    fn the_window_grows_with_the_sections_and_the_scale() {
        let mut settings = Settings {
            show_playlist: false,
            scale: 100,
            ..Settings::default()
        };
        assert_eq!(window_size(&settings), size(px(450.), px(186.)));
        settings.show_playlist = true;
        assert_eq!(
            window_size(&settings),
            size(px(450.), px(426.)),
            "a first launch shows the playlist (G10)"
        );
        assert_eq!(
            window_size(&Settings::default()),
            size(px(450.), px(426.)),
            "a first launch is at 100% again (BS35)"
        );
        settings.scale = 200;
        assert_eq!(window_size(&settings), size(px(900.), px(852.)));
        settings.scale = 100;
        settings.playlist_height = 500.;
        assert_eq!(window_size(&settings), size(px(450.), px(686.)));
        assert_eq!(SECTIONS_TOP, 186.);
    }

    /// BS35: the equalizer opens over the top of the playlist and the window
    /// keeps its height; with the playlist hidden it sits under the main
    /// section and the window grows by its height.
    #[test]
    fn the_equalizer_covers_the_playlist_s_top_instead_of_pushing_it_down() {
        let mut settings = Settings {
            scale: 100,
            playlist_height: 300.,
            ..Settings::default()
        };
        let without = window_size(&settings);
        assert_eq!(playlist_covered(&settings, false), 0.);
        settings.show_equalizer = true;
        assert_eq!(
            window_size(&settings),
            without,
            "the window keeps its height"
        );
        assert_eq!(playlist_covered(&settings, false), EQUALIZER_HEIGHT);
        settings.show_playlist = false;
        assert_eq!(window_size(&settings), size(px(450.), px(306.)));
        assert_eq!(
            playlist_covered(&settings, false),
            0.,
            "no playlist to cover"
        );
        settings.show_equalizer = false;
        assert_eq!(window_size(&settings), size(px(450.), px(186.)));
    }

    /// BS37: the search or address row fits under the equalizer with one row
    /// of the list (36 + 18 + 38 units under it); on a shorter playlist the
    /// equalizer steps aside while the row is open, and the window keeps its
    /// height.
    #[test]
    fn a_typing_row_on_a_short_playlist_moves_the_equalizer_aside() {
        let mut settings = Settings {
            show_equalizer: true,
            playlist_height: 240.,
            ..Settings::default()
        };
        assert_eq!(
            playlist_covered(&settings, true),
            EQUALIZER_HEIGHT,
            "the default fits"
        );
        settings.playlist_height = 212.;
        assert_eq!(
            playlist_covered(&settings, true),
            EQUALIZER_HEIGHT,
            "just fits"
        );
        settings.playlist_height = 211.;
        assert_eq!(playlist_covered(&settings, true), 0.);
        assert_eq!(
            playlist_covered(&settings, false),
            EQUALIZER_HEIGHT,
            "back once the row closes"
        );
        settings.playlist_height = 120.;
        let size = window_size(&settings);
        assert_eq!(playlist_covered(&settings, true), 0.);
        assert_eq!(window_size(&settings), size);
    }

    #[test]
    fn the_playlist_buttons_and_the_equalizer_fit_their_sections() {
        let buttons: f32 = PL_BUTTONS.iter().map(|(_, w)| w + PL_BUTTON_GAP).sum();
        // The bottom line keeps room for "Reading tags: 1198 of 1198" at its
        // size (BS37 added the sixth button).
        let totals = PL_X + PL_WIDTH - (PL_X + buttons + 4.);
        assert!(totals >= 140., "room for the totals: {totals}");
        assert_eq!(PL_X + PL_WIDTH + PL_X, WIDTH);
        assert!(PL_LIST_TOP_WITH_BAR >= PL_BAR.1 + PL_BAR.3);
        let section: Rect = (0., 0., WIDTH, EQUALIZER_HEIGHT);
        for rect in [EQ_ON, EQ_AUTO, EQ_GRAPH, EQ_PRESETS, EQ_SCALE] {
            assert!(inside(section, rect), "{rect:?}");
        }
        let last_band = EQ_BAND_X + 9. * EQ_BAND_STEP + EQ_SLIDER_WIDTH;
        assert!(last_band <= WIDTH - 10., "{last_band}");
        const { assert!(EQ_LABEL_TOP + EQ_LABEL_HEIGHT <= EQUALIZER_HEIGHT) };
        const { assert!(EQ_SLIDER_TOP + EQ_SLIDER_HEIGHT <= EQ_LABEL_TOP) };
    }

    #[test]
    fn everything_fits_inside_its_glass_and_the_window() {
        assert!(inside(LEFT_GLASS, (VIS.0, VIS.1, VIS.2, VIS.3)));
        assert!(inside(RIGHT_GLASS, TITLE));
        assert!(inside(RIGHT_GLASS, INFO));
        let window: Rect = (0., 0., WIDTH, MAIN_HEIGHT);
        let eq = (EQ_TOGGLE_X, BUTTONS_Y, BUTTON.0, BUTTON.1);
        let pl = (PL_TOGGLE_X, BUTTONS_Y, BUTTON.0, BUTTON.1);
        for rect in [
            LEFT_GLASS,
            RIGHT_GLASS,
            VOLUME,
            BALANCE,
            SEEK,
            (REPEAT_X, BUTTONS_Y, BUTTON.0, BUTTON.1),
            eq,
            pl,
        ] {
            assert!(inside(window, rect), "{rect:?}");
        }
        // Shuffle and Repeat follow Open with the same gap as the transport
        // group's.
        assert_eq!(SHUFFLE_X, OPEN_X + BUTTON.0 + 8.);
        assert_eq!(REPEAT_X, SHUFFLE_X + BUTTON.0 + 2.);
        assert_eq!(
            LEFT_GLASS.1 + LEFT_GLASS.3,
            VOLUME.1 + VOLUME.3,
            "the controls line up with the left glass"
        );
    }

    /// BS35: EQ and PL close the transport row at its right edge, which is
    /// the glasses' and the seek bar's; under the right glass the volume
    /// wedge starts at its left edge and the balance scale ends at its right
    /// edge.
    #[test]
    fn eq_and_pl_end_the_transport_row_and_balance_ends_under_the_glass() {
        let right = RIGHT_GLASS.0 + RIGHT_GLASS.2;
        assert_eq!(SEEK.0 + SEEK.2, right);
        assert_eq!(PL_TOGGLE_X + BUTTON.0, right);
        assert_eq!(
            EQ_TOGGLE_X + BUTTON.0 + 2.,
            PL_TOGGLE_X,
            "the transport's gap"
        );
        assert!(REPEAT_X + BUTTON.0 < EQ_TOGGLE_X);
        assert_eq!(VOLUME.0, RIGHT_GLASS.0);
        assert_eq!(BALANCE.0 + BALANCE.2, right);
        assert!(VOLUME.0 + VOLUME.2 < BALANCE.0);
        assert!(VOLUME.2 > 104., "wider than before BS35");
        assert_eq!((VOLUME.1, VOLUME.3), (BALANCE.1, BALANCE.3));
    }

    /// The play state icon stands right before the clock, inside the left
    /// glass, its 16 grid centred on the digits' upper half (spec 3, BS35).
    #[test]
    fn the_play_state_icon_stands_before_the_clock() {
        assert!(inside(LEFT_GLASS, PLAY_STATE));
        assert!(PLAY_STATE.0 + PLAY_STATE.2 <= CLOCK.0);
        let clock_end = CLOCK.0 + super::sevenseg::width("-00:00");
        assert!(clock_end <= LEFT_GLASS.2, "{clock_end}");
        let upper_half_middle = CLOCK.1 + super::sevenseg::HEIGHT / 4.;
        assert_eq!(PLAY_STATE.1 + PLAY_STATE.3 / 2., upper_half_middle);
    }

    #[test]
    fn the_visualization_holds_whole_segment_rows() {
        let rows = VIS.3 / ROW_PITCH;
        assert_eq!(rows.fract(), 0.);
        assert_eq!(rows, 12.);
    }

    /// The engine gets the file or the station, a CUE track's part of its
    /// album file, and the entry's id, by which it names the track it hands
    /// over to (spec 9).
    #[test]
    fn a_track_tells_the_engine_what_to_play() {
        use crate::audio::{Input, Range};
        let album = Track {
            id: 7,
            location: Location::File(PathBuf::from("D:/Music/Delta.flac")),
            meta: TrackMeta::default(),
            span: Some(Span {
                start: 61.2,
                end: Some(190.4),
                number: 2,
            }),
            song: None,
        };
        let engine = album.for_engine();
        assert_eq!(
            engine.input,
            Input::File(PathBuf::from("D:/Music/Delta.flac"))
        );
        assert_eq!(
            engine.range,
            Range {
                start: 61.2,
                end: Some(190.4)
            }
        );
        assert_eq!(engine.token, 7);
        let station = Track {
            id: 9,
            location: Location::Url("http://radio.example.com/live".into()),
            meta: TrackMeta::default(),
            span: None,
            song: None,
        };
        let engine = station.for_engine();
        assert_eq!(
            engine.input,
            Input::Stream("http://radio.example.com/live".into())
        );
        assert_eq!(engine.range, Range::default());
        let soundtrack = Track {
            id: 11,
            location: Location::File(PathBuf::from("D:/Games/Steppe Run.nsf")),
            meta: TrackMeta::default(),
            span: None,
            song: Some(2),
        };
        assert_eq!(
            soundtrack.for_engine().input,
            Input::Song(PathBuf::from("D:/Games/Steppe Run.nsf"), 2)
        );
        assert_eq!(soundtrack.name(), "Steppe Run, track 3");
        assert_eq!(soundtrack.key(), "D:/Games/Steppe Run.nsf::3");
    }
}
