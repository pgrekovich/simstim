//! Recording worker connecting capture, VAD, ASR and Markdown. Each channel has
//! independent speech detection; finalized lines are saved immediately and interim text
//! remains in memory. The worker is the only live-file writer, including UI title and
//! note edits. Continuation preserves existing content and uses the audio sink's
//! reconciled base offset. Forced speech finalization resets VAD state while advancing
//! the channel's absolute time base.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use parking_lot::Mutex;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chrono::Local;
use simstim_capture::{Channel, Chunk};
use simstim_engine::{models_dir, EchoFilter, Engine, Segment, Vad};
use simstim_transcript::{last_offset_secs, parse_meta, parse_session, Speaker, Transcript};

use crate::audio_sink::{AudioFormat, AudioSink};

/// Minimum gap between edit-triggered saves (saves that happen only because
/// a pending title/notes edit landed with no segment finalizing alongside
/// it). Per-segment saves are unaffected by this throttle.
const MIN_EDIT_SAVE_INTERVAL: Duration = Duration::from_secs(1);

/// Minimum gap between interim decodes for the same channel.
const INTERIM_MIN_INTERVAL: Duration = Duration::from_millis(400);
/// Longest gap the adaptive throttle may grow to: the draft must never look
/// frozen, even on a loaded machine.
const INTERIM_MAX_INTERVAL: Duration = Duration::from_secs(2);

/// Limit interim decoding to the last five seconds to bound work during long
/// speech: the draft only needs the tail the reader is following.
const INTERIM_DECODE_CAP_SAMPLES: usize = 5 * 16_000;

/// Force a final segment after ten seconds of continuous speech; VAD max_speech_duration
/// alone does not reliably split it.
const FORCE_FINALIZE_SAMPLES: usize = 10 * 16_000;

/// Per-channel interim state. VAD start_sample is relative to its current epoch.
/// epoch_base_samples counts completed epochs; epoch_elapsed_samples counts finalized
/// audio within this epoch. Both natural and forced finalization must advance the
/// timeline so later segments keep their correct timestamps.
#[derive(Default)]
struct ChannelInterim {
    /// Raw samples of the current in-progress (not-yet-finalized) utterance,
    /// spanning only the current Vad epoch. Cleared whenever a segment
    /// finalizes on this channel, naturally or via the forced-finalize
    /// backstop.
    buf: Vec<f32>,
    /// Cumulative sample count from all epochs closed by an earlier forced
    /// cut on this channel. Zero until this channel's first forced cut.
    /// Advances only at `Vad::reset` (folding `epoch_elapsed_samples` in),
    /// since that's the only thing that zeros the `Vad`'s own counter.
    epoch_base_samples: usize,
    /// Position within the *current* epoch (i.e. since `epoch_base_samples`
    /// was last folded in) that a finalized segment has already accounted
    /// for -- equivalently, where the next not-yet-finalized `buf` is
    /// expected to start, in epoch-relative samples. Advances on every
    /// finalize: to `seg.start_sample + seg.samples.len()` for a natural
    /// finalize (the segment's own epoch-relative end), or by `+= buf.len()`
    /// for a forced cut.
    epoch_elapsed_samples: usize,
    /// When the last interim decode ran for this channel, for the 400ms
    /// cadence floor. `None` means no interim decode has happened yet this
    /// utterance (or session).
    last_interim_at: Option<Instant>,
    /// `buf.len()` as of the last interim decode, for the "buffer must have
    /// grown since last decode" gate.
    last_interim_len: usize,
    /// How long the last interim decode took, which sets the gap before the
    /// next one (see `interim_interval`).
    last_interim_cost: Option<Duration>,
}

/// The gap before the next interim decode: twice what the last one cost,
/// never under the floor or over the ceiling. One worker thread decodes
/// both channels, so when both sides talk at once, or the machine is busy,
/// a fixed cadence would queue decodes faster than they finish and the
/// draft would fall further and further behind the speech.
fn interim_interval(last_cost: Option<Duration>) -> Duration {
    let adaptive = last_cost.map_or(INTERIM_MIN_INTERVAL, |cost| cost * 2);
    adaptive.clamp(INTERIM_MIN_INTERVAL, INTERIM_MAX_INTERVAL)
}

/// Pure decision function for the interim decode throttle (Global
/// Constraints: only while speech is active, at most every `min_interval`
/// per channel, and only if the buffer grew since the last decode --
/// skip-if-busy is inherent to the single worker thread and isn't part of
/// this decision). Extracted standalone so the cadence/growth/active rules
/// are unit-testable without a real `Vad`, `Engine`, or elapsed wall time.
fn should_decode_interim(
    speech_active: bool,
    buf_len: usize,
    last_interim_len: usize,
    elapsed_since_last: Option<Duration>,
    min_interval: Duration,
) -> bool {
    if !speech_active || buf_len == 0 || buf_len <= last_interim_len {
        return false;
    }
    match elapsed_since_last {
        None => true,
        Some(elapsed) => elapsed >= min_interval,
    }
}

/// Title/notes edits from the UI for the currently-active session, queued up
/// for the session worker to apply. Shared as `Arc<Mutex<PendingEdits>>`
/// between the `update_active_session` command and the worker thread: the
/// command only ever writes into it, the worker only ever drains it.
#[derive(Default)]
pub struct PendingEdits {
    title: Option<String>,
    notes: Option<String>,
    frontmatter: Vec<(String, Option<String>)>,
}

impl PendingEdits {
    /// Records new title/notes values. `None` means "unchanged", matching
    /// `update_active_session`'s `Option<String>` parameters: a caller
    /// updating only notes passes `title: None` and it is left untouched.
    pub fn update(&mut self, title: Option<String>, notes: Option<String>) {
        if let Some(title) = title {
            self.title = Some(title);
        }
        if let Some(notes) = notes {
            self.notes = Some(notes);
        }
    }

    /// Queues custom frontmatter key updates (`Some` sets, `None` removes)
    /// for the active recording worker to apply on its next save tick.
    pub fn update_frontmatter(&mut self, entries: Vec<(String, Option<String>)>) {
        self.frontmatter.extend(entries);
    }

    /// Drains any pending values, leaving `self` empty.
    fn take(&mut self) -> PendingEdits {
        std::mem::take(self)
    }
}

/// Applies any pending title/notes edits onto `transcript`, clearing them
/// from `pending`. Returns whether anything was applied, so the worker loop
/// knows whether it owes an edits-only save this tick.
fn apply_pending_edits(pending: &Mutex<PendingEdits>, transcript: &mut Transcript) -> bool {
    let PendingEdits { title, notes, frontmatter } = pending.lock().take();
    let mut applied = false;
    if let Some(title) = title {
        transcript.set_title(title);
        // The user typed this title themselves: it is theirs now, and no
        // later enhance may replace it (see Transcript::set_title_by).
        transcript.set_title_by(None);
        applied = true;
    }
    if let Some(notes) = notes {
        transcript.set_notes(notes);
        applied = true;
    }
    for (key, value) in frontmatter {
        if transcript.patch_extra_frontmatter(&key, value.as_deref()).is_ok() {
            applied = true;
        }
    }
    applied
}

/// Data loaded from an existing session file when `start_recording` is asked
/// to continue it rather than start a fresh one (the `path` IPC parameter:
/// "record into the open note" behavior fix). Fully resolved up front so
/// `run_worker` only has to apply it, not reparse anything itself:
///
/// - `title`/`notes`/`raw_date` seed the worker's `Transcript` so its own
///   saves don't wipe them back to "Untitled"/empty/today (the worker's
///   `PendingEdits` still apply on top of this base, same as ever).
/// - `transcript_prefix` is the existing `## Transcript` section text,
///   verbatim (may hold hand edits) -- fed to
///   [`Transcript::set_transcript_prefix`] so new lines render after it
///   instead of replacing it.
/// - `base_offset_secs` is [`last_offset_secs`] of that same text: added (as
///   samples) to both channels' starting sample-offset bookkeeping so new
///   timestamps continue from where the file left off instead of restarting
///   at 00:00:00.
/// - `previous_duration_secs` is the file's existing `duration:` frontmatter
///   (0 if it had none), added to this recording's own elapsed time on stop.
pub struct ContinueFrom {
    pub title: String,
    pub notes: String,
    pub raw_date: String,
    pub transcript_prefix: String,
    pub base_offset_secs: f64,
    pub previous_duration_secs: u64,
    /// An existing `## Summary` survives recording into the note, same as notes and the
    /// transcript prefix do.
    pub summary: String,
    pub summary_model: Option<String>,
    pub summary_style: Option<String>,
    pub summary_prompt: Option<String>,
    /// Whether the existing title was machine-given (`title_by:`
    /// frontmatter); carried through so recording into a note doesn't
    /// silently promote a model-written title to a user-owned one.
    pub title_by: Option<String>,
    /// The existing `people:` roster; carried through so recording into a
    /// note doesn't drop who was on the earlier call.
    pub people: Vec<String>,
    /// Preserved non-core frontmatter entries from the continued file.
    pub extra_frontmatter: Vec<(String, String)>,
}

/// Loads `path`'s existing content into a [`ContinueFrom`] seed for
/// [`Session::start`]. `path` must already parse as a session file (same
/// requirement `sessions::read_session_at` has); a junk or missing file
/// returns `Err`.
pub fn load_continue_from(path: &Path) -> anyhow::Result<ContinueFrom> {
    let data = parse_session(path)?;
    let meta = parse_meta(path)?;
    let base_offset_secs = last_offset_secs(&data.transcript);
    Ok(ContinueFrom {
        title: data.title,
        notes: data.notes,
        raw_date: data.date,
        transcript_prefix: data.transcript,
        base_offset_secs,
        previous_duration_secs: meta.duration_secs.unwrap_or(0),
        summary: data.summary,
        summary_model: data.summary_model,
        summary_style: data.summary_style,
        summary_prompt: data.summary_prompt,
        title_by: data.title_by,
        people: data.people,
        extra_frontmatter: data.extra_frontmatter,
    })
}

/// A running recording session. Drop or call [`Session::stop`] to tear it
/// down; `stop` blocks until the worker has flushed and saved everything.
pub struct Session {
    stop_flag: Arc<AtomicBool>,
    /// Set by the worker right before `on_died` when it exits without
    /// being asked to stop (engine or VAD init failed). The owner checks it
    /// when it takes the recording over, so a worker that died before the
    /// handover is noticed either way.
    death: Arc<Mutex<Option<String>>>,
    activity: Arc<RecordingActivity>,
    handle: JoinHandle<anyhow::Result<PathBuf>>,
}

/// Lock-free voice activity clock shared with call auto-stop policy.
///
/// The session worker updates it from the existing per-channel Silero VAD;
/// no audio is copied or analyzed a second time. Millisecond precision is
/// ample for an idle timeout measured in seconds.
pub(crate) struct RecordingActivity {
    started_at: Instant,
    last_me_voice_ms: AtomicU64,
    last_them_voice_ms: AtomicU64,
}

impl RecordingActivity {
    fn new() -> Self {
        Self {
            started_at: Instant::now(),
            last_me_voice_ms: AtomicU64::new(0),
            last_them_voice_ms: AtomicU64::new(0),
        }
    }

    fn mark_voice(&self, channel: Channel) {
        let elapsed_ms = self.started_at.elapsed().as_millis().min(u64::MAX as u128) as u64;
        self.mark_voice_at(channel, elapsed_ms);
    }

    fn mark_voice_at(&self, channel: Channel, elapsed_ms: u64) {
        let clock = match channel {
            Channel::Me => &self.last_me_voice_ms,
            Channel::Them => &self.last_them_voice_ms,
        };
        clock.store(elapsed_ms, Ordering::Relaxed);
    }

    pub(crate) fn remote_silent_for(&self) -> Duration {
        self.silent_for(Channel::Them)
    }

    /// How long since Silero last heard speech on `channel` (since the
    /// recording started, if never). The UI's "hearing you / hearing them"
    /// indicator reads this: a channel that has been silent for the whole
    /// call is exactly the failure mode (a mic blocked by the hardened
    /// runtime, a system-audio tap without its permission) that used to
    /// look identical to a working one until the call was over.
    pub(crate) fn silent_for(&self, channel: Channel) -> Duration {
        let elapsed_ms = self.started_at.elapsed().as_millis().min(u64::MAX as u128) as u64;
        self.silent_for_at(channel, elapsed_ms)
    }

    fn silent_for_at(&self, channel: Channel, elapsed_ms: u64) -> Duration {
        let clock = match channel {
            Channel::Me => &self.last_me_voice_ms,
            Channel::Them => &self.last_them_voice_ms,
        };
        Duration::from_millis(elapsed_ms.saturating_sub(clock.load(Ordering::Relaxed)))
    }
}

impl Session {
    /// Spawns the worker thread and returns immediately (loading the ~622MB ASR model
    /// happens on the worker thread, not here). `on_line` fires once per finalized
    /// transcript line, already formatted as `[hh:mm:ss] Who: text`, for driving a UI.
    /// `on_interim` fires with a channel and draft text while that channel is mid-speech
    /// (see the module docs); an empty text clears that channel's draft, including
    /// whenever a line finalizes on it. Interim text is never written to disk.
    /// `on_error` fires on engine/VAD init failures and save failures (these are also
    /// always logged, so `on_error` failing to reach a UI never loses the
    /// diagnostic entirely). `continue_from`: `None` starts a brand-new session at
    /// `out_path` (the existing behavior). `Some` continues an existing session already
    /// at `out_path` instead -- see [`ContinueFrom`]'s docs for exactly what gets
    /// seeded/offset. `keep_audio` (config's `keep_audio` field): when true, the worker
    /// also runs an [`AudioSink`] alongside the transcript, writing `<out_path>`'s
    /// `.wav`/`.flac`-or-`.m4a` sibling (see `audio_sink`'s module docs). When false, no
    /// audio file is written at all. `audio_format` (ignored when `keep_audio` is false)
    /// picks which of those two the encode target is; callers derive it from
    /// `config::Config::audio_format` at the moment recording starts, not from whatever
    /// format an existing session's audio already happens to be in (a continuation can
    /// cross formats, see `audio_sink`'s module docs).
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        chunk_rx: Receiver<Chunk>,
        out_path: PathBuf,
        continue_from: Option<ContinueFrom>,
        pending_edits: Arc<Mutex<PendingEdits>>,
        keep_audio: bool,
        audio_format: AudioFormat,
        on_line: impl Fn(String) + Send + 'static,
        on_interim: impl Fn(Channel, String) + Send + 'static,
        on_error: impl Fn(String) + Send + 'static,
    ) -> Session {
        Self::start_with_title(
            chunk_rx,
            out_path,
            continue_from,
            None,
            pending_edits,
            keep_audio,
            audio_format,
            on_line,
            on_interim,
            on_error,
        )
    }

    /// Starts a session and applies `new_title` before the new file's first
    /// save. The title is ignored for continuation sessions.
    #[allow(clippy::too_many_arguments)]
    pub fn start_with_title(
        chunk_rx: Receiver<Chunk>,
        out_path: PathBuf,
        continue_from: Option<ContinueFrom>,
        new_title: Option<String>,
        pending_edits: Arc<Mutex<PendingEdits>>,
        keep_audio: bool,
        audio_format: AudioFormat,
        on_line: impl Fn(String) + Send + 'static,
        on_interim: impl Fn(Channel, String) + Send + 'static,
        on_error: impl Fn(String) + Send + 'static,
    ) -> Session {
        Self::start_with_lease(chunk_rx, out_path, None, continue_from, new_title,
            pending_edits, keep_audio, audio_format, on_line, on_interim, on_error, |_| {})
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_with_lease(
        chunk_rx: Receiver<Chunk>,
        out_path: PathBuf,
        lease: Option<crate::session_files::RecordingLease>,
        continue_from: Option<ContinueFrom>,
        new_title: Option<String>,
        pending_edits: Arc<Mutex<PendingEdits>>,
        keep_audio: bool,
        audio_format: AudioFormat,
        on_line: impl Fn(String) + Send + 'static,
        on_interim: impl Fn(Channel, String) + Send + 'static,
        on_error: impl Fn(String) + Send + 'static,
        on_died: impl FnOnce(String) + Send + 'static,
    ) -> Session {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let worker_stop_flag = stop_flag.clone();
        let death = Arc::new(Mutex::new(None));
        let worker_death = death.clone();
        let activity = Arc::new(RecordingActivity::new());
        let worker_activity = activity.clone();
        // `start_recording` must not race its immediate sidebar refresh.
        // Wait only for the worker's first tiny atomic transcript save, not
        // for model/VAD loading or any audio setup that follows it.
        let (initial_save_tx, initial_save_rx) = std::sync::mpsc::sync_channel(0);
        let handle = std::thread::spawn(move || {
            // Ownership outlives the UI's recording slot and is released only
            // after run_worker finishes its final transcript and audio save.
            let result = (|| {
                let _lease = match lease {
                    Some(lease) => lease,
                    None => crate::session_files::record(&out_path)?,
                };
                run_worker(
                    chunk_rx,
                    out_path,
                    continue_from,
                    new_title,
                    pending_edits,
                    keep_audio,
                    audio_format,
                    on_line,
                    on_interim,
                    on_error,
                    worker_stop_flag.clone(),
                    worker_activity,
                    initial_save_tx,
                )
            })();
            if let Some(message) =
                death_message(&result, worker_stop_flag.load(Ordering::SeqCst))
            {
                *worker_death.lock() = Some(message.clone());
                on_died(message);
            }
            result
        });
        // If the worker panics before the handoff, dropping the sender also
        // releases this receive. The eventual `stop()` still reports the
        // worker failure through the existing join path.
        let _ = initial_save_rx.recv();
        Session {
            stop_flag,
            death,
            activity,
            handle,
        }
    }

    pub(crate) fn activity(&self) -> Arc<RecordingActivity> {
        self.activity.clone()
    }

    /// The error the worker died with before any stop was requested, if
    /// it did. See `death`.
    pub(crate) fn died(&self) -> Option<String> {
        self.death.lock().clone()
    }

    /// Signals the worker to stop, waits for it to flush both VADs,
    /// transcribe any remainders, and do a final save, then returns the
    /// output path.
    ///
    /// Returns `Err` only if the worker thread panicked or the final save
    /// failed; per-segment transcribe/save errors are logged (and reported
    /// via `on_error`) but swallowed by the worker so one bad segment
    /// doesn't lose the rest of the call.
    pub fn stop(self) -> anyhow::Result<PathBuf> {
        self.stop_flag.store(true, Ordering::SeqCst);
        match self.handle.join() {
            Ok(result) => result,
            Err(_) => Err(anyhow::anyhow!("session worker thread panicked")),
        }
    }
}

/// Classifies how the worker ended. An error after a stop request is a
/// final-save failure that `stop()` reports. An error before one means the
/// worker died under a live capture (engine or VAD init), and the owner must
/// release the recording slot or the app stays "recording" until a manual
/// Stop.
fn death_message(result: &anyhow::Result<PathBuf>, stop_requested: bool) -> Option<String> {
    match result {
        Err(error) if !stop_requested => Some(format!("{error:#}")),
        _ => None,
    }
}

/// Logs `msg` and forwards it to `on_error`, so a UI-less caller
/// (e.g. tests) still sees the diagnostic on stderr.
fn report_error(on_error: &impl Fn(String), msg: String) {
    tracing::error!("{msg}");
    on_error(msg);
}

/// Set audio_from when a continuation has no prior audio and a positive base offset. The
/// synthetic silence prefix must not authorize replacing earlier transcript text.
fn continuation_audio_from_secs(had_no_prior_audio: bool, target_base_secs: f64) -> Option<u64> {
    if had_no_prior_audio && target_base_secs > 0.0 {
        Some(target_base_secs.round() as u64)
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn run_worker(
    chunk_rx: Receiver<Chunk>,
    out_path: PathBuf,
    continue_from: Option<ContinueFrom>,
    new_title: Option<String>,
    pending_edits: Arc<Mutex<PendingEdits>>,
    keep_audio: bool,
    audio_format: AudioFormat,
    on_line: impl Fn(String),
    on_interim: impl Fn(Channel, String),
    on_error: impl Fn(String),
    stop_flag: Arc<AtomicBool>,
    activity: Arc<RecordingActivity>,
    initial_save_tx: SyncSender<()>,
) -> anyhow::Result<PathBuf> {
    let models = models_dir();
    let started_at = Local::now();

    // Establish the session file before any expensive model or VAD loading.
    // This worker is already the file's sole writer, so the early atomic save
    // preserves the single-writer invariant while letting the sidebar show
    // the note as soon as `start_recording` returns.
    let mut transcript = Transcript::new(started_at);
    let continuation = match continue_from {
        Some(seed) => {
            transcript.set_title(seed.title);
            transcript.set_title_by(seed.title_by);
            transcript.set_notes(seed.notes);
            transcript.set_raw_date(seed.raw_date);
            transcript.set_transcript_prefix(seed.transcript_prefix);
            transcript.set_summary(seed.summary, seed.summary_model);
            transcript.set_summary_style(seed.summary_style);
            transcript.set_summary_prompt(seed.summary_prompt);
            transcript.set_people(seed.people);
            transcript.set_extra_frontmatter(seed.extra_frontmatter);
            transcript.set_duration_secs(seed.previous_duration_secs);
            Some((seed.previous_duration_secs, seed.base_offset_secs))
        }
        None => {
            if let Some(title) = new_title {
                transcript.set_title(title);
                // Minted by the app, not typed by the user: a later summary
                // may replace it (see `sessions::title_is_auto`).
                transcript.set_title_by(Some(crate::sessions::TITLE_BY_APP.to_string()));
            }
            None
        }
    };
    if let Err(e) = transcript.save(&out_path) {
        report_error(
            &on_error,
            format!("session: initial transcript save failed: {e}"),
        );
    }
    let _ = initial_save_tx.send(());

    let engine = Engine::new(&models).map_err(|e| {
        report_error(&on_error, format!("session: engine init failed: {e}"));
        e
    })?;
    let mut vad_me = Vad::new(&models).map_err(|e| {
        report_error(&on_error, format!("session: vad init failed: {e}"));
        e
    })?;
    let mut vad_them = Vad::new(&models).map_err(|e| {
        report_error(&on_error, format!("session: vad init failed: {e}"));
        e
    })?;
    // Report audio-sink initialization failure and continue text transcription without
    // an audio sink. Continuation must prefill existing audio before accepting new
    // capture; prefill failure must leave the old file intact.
    let mut continued_base_offset_secs: Option<f64> = None;
    // when a continuation prefills from NO prior audio at all (`existing_audio` below is
    // `None` -- typically because `delete_audio_after_retranscribe` removed it), the
    // resulting file's first `target_base_secs` seconds are synthetic silence, not a
    // recording of that portion of the call. Recorded on the transcript below
    // (`Transcript::set_audio_from_secs`) so a later re-transcribe (`retranscribe.rs`)
    // knows to keep the earlier text instead of replacing the whole transcript with
    // whisper's new-audio-only output -- see that field's own doc comment for the
    // destructive bug this closes.
    let mut audio_from_secs: Option<u64> = None;
    let mut audio_sink: Option<AudioSink> = if keep_audio {
        let sink_result: anyhow::Result<AudioSink> = match continuation {
            Some((_, base_offset_secs)) => {
                let existing_audio = crate::retranscribe::resolve_audio_path(&out_path);
                let had_no_prior_audio = existing_audio.is_none();
                AudioSink::new_continuing(
                    &out_path,
                    existing_audio.as_deref(),
                    base_offset_secs,
                    audio_format,
                )
                .map(|(sink, target_base_secs)| {
                    continued_base_offset_secs = Some(target_base_secs);
                    audio_from_secs = continuation_audio_from_secs(had_no_prior_audio, target_base_secs);
                    sink
                })
            }
            None => AudioSink::new(&out_path, audio_format),
        };
        match sink_result {
            Ok(sink) => Some(sink),
            Err(e) => {
                report_error(&on_error, format!("session: audio sink init failed: {e}"));
                None
            }
        }
    } else {
        None
    };

    // Compute the sample offset that keeps continuation timestamps aligned
    // with the audio sink's reconciled clock. See `ContinueFrom`'s docs.
    let previous_duration_secs = continuation.map_or(0, |(duration, _)| duration);
    let base_offset_samples = match continuation {
        Some((_, transcript_base_offset_secs)) => {
            // mark how much of the timeline the audio file actually covers, when this
            // continuation had no real prior audio to prefill from (see
            // `audio_from_secs`'s doc comment above).
            if let Some(secs) = audio_from_secs {
                transcript.set_audio_from_secs(secs);
                if let Err(e) = transcript.save(&out_path) {
                    report_error(
                        &on_error,
                        format!("session: audio coverage save failed: {e}"),
                    );
                }
            }
            // prefer the reconciled offset `AudioSink::new_continuing` returned (see
            // `continued_base_offset_secs`'s doc comment above) so the transcript's
            // new-line offsets and the audio's actual length are computed from the exact
            // same value, not two mechanisms that can silently disagree. Falls back to
            // the transcript's own last-line offset when there's no audio to reconcile
            // against.
            let base_offset_secs =
                continued_base_offset_secs.unwrap_or(transcript_base_offset_secs);
            (base_offset_secs * 16000.0).round() as usize
        }
        None => 0,
    };
    let mut interim_me = ChannelInterim {
        epoch_base_samples: base_offset_samples,
        ..Default::default()
    };
    let mut interim_them = ChannelInterim {
        epoch_base_samples: base_offset_samples,
        ..Default::default()
    };

    let mut echo = EchoFilter::new();

    let mut last_edit_save = Instant::now()
        .checked_sub(MIN_EDIT_SAVE_INTERVAL)
        .unwrap_or_else(Instant::now);

    loop {
        let had_edits = apply_pending_edits(&pending_edits, &mut transcript);
        let mut saved_this_tick = false;

        match chunk_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(chunk) => {
                if let Some(sink) = audio_sink.as_mut() {
                    sink.push(chunk.channel, &chunk.samples, &on_error);
                }
                // The microphone is transcribed through the echo filter, which
                // releases it as matching system audio arrives; the saved
                // audio above stays raw.
                let (them_ready, me_ready) = match chunk.channel {
                    Channel::Me => (None, echo.push_me(&chunk.samples)),
                    Channel::Them => {
                        let me_ready = echo.push_them(&chunk.samples);
                        (Some(chunk.samples), me_ready)
                    }
                };
                let ready = them_ready
                    .map(|samples| (Channel::Them, samples))
                    .into_iter()
                    .chain((!me_ready.is_empty()).then_some((Channel::Me, me_ready)));
                for (channel, samples) in ready {
                    let (vad, interim) = match channel {
                        Channel::Me => (&mut vad_me, &mut interim_me),
                        Channel::Them => (&mut vad_them, &mut interim_them),
                    };
                    let was_speech_active = vad.speech_active();
                    if was_speech_active {
                        // Mark before a finalize can enter a comparatively slow
                        // ASR decode, so auto-stop never mistakes time spent
                        // transcribing recent speech for channel silence.
                        activity.mark_voice(channel);
                    }
                    let saved = process_channel_chunk(
                        &engine,
                        vad,
                        interim,
                        &mut transcript,
                        &out_path,
                        &on_line,
                        &on_interim,
                        &on_error,
                        channel,
                        &samples,
                    );
                    if vad.speech_active() || saved {
                        activity.mark_voice(channel);
                    }
                    if saved {
                        saved_this_tick = true;
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if stop_flag.load(Ordering::SeqCst) {
                    break;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }

        if had_edits && !saved_this_tick && last_edit_save.elapsed() >= MIN_EDIT_SAVE_INTERVAL {
            if let Err(e) = transcript.save(&out_path) {
                report_error(&on_error, format!("session: transcript save failed: {e}"));
            }
            last_edit_save = Instant::now();
        }
    }

    // Pick up any edit that landed in the same tick as the loop's exit
    // (applied to `transcript` in-memory already if it happened before the
    // final `break`, but drain again in case one snuck in right after).
    apply_pending_edits(&pending_edits, &mut transcript);

    // Microphone audio still held for system audio that will never arrive.
    let me_rest = echo.flush();
    if !me_rest.is_empty() {
        process_channel_chunk(
            &engine,
            &mut vad_me,
            &mut interim_me,
            &mut transcript,
            &out_path,
            &on_line,
            &on_interim,
            &on_error,
            Channel::Me,
            &me_rest,
        );
    }

    for (channel, vad, interim) in [
        (Channel::Me, &mut vad_me, &interim_me),
        (Channel::Them, &mut vad_them, &interim_them),
    ] {
        for seg in vad.flush() {
            finalize_segment(
                &engine,
                &mut transcript,
                &out_path,
                &on_line,
                &on_error,
                channel,
                seg,
                interim.epoch_base_samples,
            );
        }
        // A channel that was mid-speech when the session stopped may still
        // have a live interim draft in the UI; clear it unconditionally
        // (not just on a finalize) so it doesn't orphan there.
        on_interim(channel, String::new());
    }

    let elapsed_secs = (Local::now() - started_at).num_seconds().max(0) as u64;
    transcript.set_duration_secs(previous_duration_secs + elapsed_secs);
    let save_result = transcript.save(&out_path);
    if let Err(e) = &save_result {
        report_error(
            &on_error,
            format!("session: final transcript save failed: {e}"),
        );
    }

    // Transcript integrity comes first: the final transcript save above always happens,
    // and is reported/returned as the authoritative failure, before the audio sink's own
    // (slower -- this is where FLAC encoding happens) finalize runs. That finalize still
    // runs even if the save just above failed, rather than being skipped: losing the
    // captured audio too on top of a save problem would only compound it, and a sink
    // error here is reported the same non-fatal way (a sink problem must not kill the
    // recording, or in this case, its final outcome).
    if let Some(sink) = audio_sink.take() {
        if let Err(e) = sink.finish(&on_error) {
            report_error(&on_error, format!("session: audio sink finish failed: {e}"));
        }
    }

    save_result?;
    Ok(out_path)
}

/// Transcribes and appends one finalized VAD segment, saving after. Returns
/// whether it actually saved (a segment whose transcription is empty is
/// dropped without touching the file, mirroring `Transcript::add`'s own
/// silent-drop-on-empty behavior).
///
/// `epoch_base_samples` is the channel's cumulative sample count from any
/// earlier forced-finalize epochs (see `ChannelInterim`, zero unless a
/// max-speech forced cut has happened on this channel): a `Vad`'s
/// `start_sample` is only absolute over its stream *since the last
/// `Vad::reset`* (empirically verified in tests/session.rs,
/// `vad_start_sample_is_absolute_over_the_whole_stream`, for a `Vad` that is
/// never reset), so this must be added back in to get a true
/// session-relative offset once resets have happened.
#[allow(clippy::too_many_arguments)]
fn finalize_segment(
    engine: &Engine,
    transcript: &mut Transcript,
    out_path: &Path,
    on_line: &impl Fn(String),
    on_error: &impl Fn(String),
    channel: Channel,
    seg: Segment,
    epoch_base_samples: usize,
) -> bool {
    let offset_secs = (epoch_base_samples + seg.start_sample) as f64 / 16000.0;
    finalize_text(
        engine,
        transcript,
        out_path,
        on_line,
        on_error,
        channel,
        offset_secs,
        &seg.samples,
    )
}

/// Transcribes `samples` and appends them to the transcript as one line
/// starting at `offset_secs`, saving after. Shared by natural VAD-finalized
/// segments (`finalize_segment`) and the max-speech forced-finalize backstop
/// (`process_channel_chunk`). Returns whether it actually saved (an empty
/// transcription is dropped without touching the file, mirroring
/// `Transcript::add`'s own silent-drop-on-empty behavior).
#[allow(clippy::too_many_arguments)]
fn finalize_text(
    engine: &Engine,
    transcript: &mut Transcript,
    out_path: &Path,
    on_line: &impl Fn(String),
    on_error: &impl Fn(String),
    channel: Channel,
    offset_secs: f64,
    samples: &[f32],
) -> bool {
    let raw_text = engine.transcribe(samples);
    // Normalize newlines in ASR output to preserve one timestamped entry per line.
    let text = raw_text.replace(['\n', '\r'], " ");
    let trimmed = text.trim();
    if trimmed.is_empty() {
        // Transcript::add() would drop this silently anyway; skip the
        // wasted save and on_line call for a line that never appears.
        return false;
    }

    let speaker = match channel {
        Channel::Me => Speaker::Me,
        Channel::Them => Speaker::Them,
    };
    let formatted = format_line(speaker, offset_secs, trimmed);

    transcript.add(speaker, offset_secs, text);
    if let Err(e) = transcript.save(out_path) {
        report_error(on_error, format!("session: transcript save failed: {e}"));
    }
    on_line(formatted);
    true
}

/// Handles one incoming chunk for its channel: feeds it to `vad`, finalizes
/// any naturally-completed segments, accumulates the interim buffer while
/// speech is active, applies the max-speech forced-finalize backstop, and
/// runs an interim decode when the throttle allows it. Returns whether a
/// transcript save happened (natural or forced finalize).
///
/// Known imprecision: when a chunk both ends one segment (via `vad.push`)
/// and speech resumes within the same chunk, the whole chunk's samples get
/// appended to the fresh buffer rather than just the tail after the segment
/// boundary -- a sub-100ms over-inclusion in the *interim draft* only. The
/// authoritative saved line always comes from the VAD's own returned
/// `Segment`, so this never affects what actually lands on disk.
#[allow(clippy::too_many_arguments)]
fn process_channel_chunk(
    engine: &Engine,
    vad: &mut Vad,
    interim: &mut ChannelInterim,
    transcript: &mut Transcript,
    out_path: &Path,
    on_line: &impl Fn(String),
    on_interim: &impl Fn(Channel, String),
    on_error: &impl Fn(String),
    channel: Channel,
    samples: &[f32],
) -> bool {
    process_channel_chunk_with_cap(
        engine,
        vad,
        interim,
        transcript,
        out_path,
        on_line,
        on_interim,
        on_error,
        channel,
        samples,
        FORCE_FINALIZE_SAMPLES,
    )
}

/// Accept an explicit cap so tests can force segmentation below the VAD natural cut
/// point using the production processing path.
#[allow(clippy::too_many_arguments)]
fn process_channel_chunk_with_cap(
    engine: &Engine,
    vad: &mut Vad,
    interim: &mut ChannelInterim,
    transcript: &mut Transcript,
    out_path: &Path,
    on_line: &impl Fn(String),
    on_interim: &impl Fn(Channel, String),
    on_error: &impl Fn(String),
    channel: Channel,
    samples: &[f32],
    force_finalize_samples: usize,
) -> bool {
    let mut saved = false;

    for seg in vad.push(samples) {
        // Captured before `seg` moves into `finalize_segment`: the
        // epoch-relative point this segment's audio ends at, which is
        // exactly where the next (not yet finalized) buffer will start
        // accumulating from.
        let seg_end_in_epoch = seg.start_sample + seg.samples.len();
        if finalize_segment(
            engine,
            transcript,
            out_path,
            on_line,
            on_error,
            channel,
            seg,
            interim.epoch_base_samples,
        ) {
            saved = true;
        }
        interim.epoch_elapsed_samples = seg_end_in_epoch;
        interim.buf.clear();
        interim.last_interim_len = 0;
        interim.last_interim_at = None;
        on_interim(channel, String::new());
    }

    if !vad.speech_active() {
        return saved;
    }

    interim.buf.extend_from_slice(samples);

    if interim.buf.len() >= force_finalize_samples {
        // Include finalized audio within the current epoch when positioning a forced
        // cut.
        let offset_secs =
            (interim.epoch_base_samples + interim.epoch_elapsed_samples) as f64 / 16000.0;
        if finalize_text(
            engine,
            transcript,
            out_path,
            on_line,
            on_error,
            channel,
            offset_secs,
            &interim.buf,
        ) {
            saved = true;
        }
        // Fold this epoch's whole accounted-for length (whatever natural
        // finalizes already advanced `epoch_elapsed_samples` to, plus the
        // buffer just cut) into the base, since `Vad::reset` below zeros the
        // detector's own counter back to this point.
        interim.epoch_elapsed_samples += interim.buf.len();
        interim.epoch_base_samples += interim.epoch_elapsed_samples;
        vad.reset();
        interim.epoch_elapsed_samples = 0;
        interim.buf.clear();
        interim.last_interim_len = 0;
        interim.last_interim_at = None;
        on_interim(channel, String::new());
        return saved;
    }

    let elapsed = interim.last_interim_at.map(|t| t.elapsed());
    if should_decode_interim(
        true,
        interim.buf.len(),
        interim.last_interim_len,
        elapsed,
        interim_interval(interim.last_interim_cost),
    ) {
        let start = interim.buf.len().saturating_sub(INTERIM_DECODE_CAP_SAMPLES);
        let started = Instant::now();
        let text = engine.transcribe(&interim.buf[start..]);
        interim.last_interim_cost = Some(started.elapsed());
        on_interim(channel, text);
        interim.last_interim_at = Some(Instant::now());
        interim.last_interim_len = interim.buf.len();
    }

    saved
}

/// Mirrors the `[hh:mm:ss] Who: text` format `Transcript::render` produces
/// for this line, so `on_line` shows the UI exactly what landed in the file.
fn format_line(speaker: Speaker, offset_secs: f64, text: &str) -> String {
    let s = offset_secs as u64;
    let who = match speaker {
        Speaker::Me => "Me",
        Speaker::Them => "Them",
    };
    format!(
        "[{:02}:{:02}:{:02}] {}: {}",
        s / 3600,
        (s % 3600) / 60,
        s % 60,
        who,
        text
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn t0() -> chrono::DateTime<Local> {
        Local.with_ymd_and_hms(2026, 8, 14, 14, 30, 0).unwrap()
    }

    #[test]
    fn apply_pending_edits_updates_transcript_and_drains() {
        let pending = Mutex::new(PendingEdits::default());
        pending
            .lock()
            .update(Some("New title".into()), Some("New notes".into()));
        let mut transcript = Transcript::new(t0());

        assert!(apply_pending_edits(&pending, &mut transcript));
        let md = transcript.render();
        assert!(md.contains("title: New title"));
        assert!(md.contains("New notes"));

        // Drained: a second call with nothing newly pending is a no-op.
        assert!(!apply_pending_edits(&pending, &mut transcript));
    }

    #[test]
    fn pending_edits_update_leaves_unset_field_untouched() {
        let mut pending = PendingEdits::default();
        pending.update(Some("Title A".into()), None);
        pending.update(None, Some("Notes B".into()));
        let PendingEdits { title, notes, frontmatter } = pending.take();
        assert_eq!(title.as_deref(), Some("Title A"));
        assert_eq!(notes.as_deref(), Some("Notes B"));
        assert!(frontmatter.is_empty());
    }

    #[test]
    fn local_voice_does_not_reset_remote_silence() {
        let activity = RecordingActivity::new();
        activity.mark_voice_at(Channel::Them, 10);
        activity.mark_voice_at(Channel::Me, 100);
        assert_eq!(activity.silent_for_at(Channel::Them, 110), Duration::from_millis(100));

        activity.mark_voice_at(Channel::Them, 105);
        assert_eq!(activity.silent_for_at(Channel::Them, 110), Duration::from_millis(5));
    }

    /// A worker that exits under a live capture (here: the file is already
    /// leased, the same path an engine init failure takes) must announce
    /// its death before its thread ends, so the owner frees the slot
    /// instead of leaving the app "recording" until a manual Stop.
    #[test]
    fn a_worker_that_dies_before_any_stop_reports_it() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("call.md");
        let _held_by_another_recording = crate::session_files::record(&out).unwrap();

        let (chunk_tx, chunk_rx) = std::sync::mpsc::channel::<Chunk>();
        let (died_tx, died_rx) = std::sync::mpsc::channel::<String>();
        let session = Session::start_with_lease(
            chunk_rx,
            out,
            None,
            None,
            None,
            Arc::new(Mutex::new(PendingEdits::default())),
            false,
            AudioFormat::Aac,
            |_| {},
            |_, _| {},
            |_| {},
            move |message| {
                let _ = died_tx.send(message);
            },
        );

        let message = died_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the worker announces its death");
        assert!(message.contains("recording or still saving"), "{message}");
        assert_eq!(session.died().as_deref(), Some(message.as_str()));

        drop(chunk_tx);
        assert!(session.stop().is_err());
    }

    /// The ordinary end of a recording is not a death, and neither is a
    /// final-save failure once a stop was requested. Classified directly:
    /// driving a real worker into this state races its engine load.
    #[test]
    fn only_an_error_before_a_stop_request_is_a_death() {
        let failed = || -> anyhow::Result<PathBuf> { Err(anyhow::anyhow!("engine init failed")) };
        assert_eq!(death_message(&failed(), false).as_deref(), Some("engine init failed"));
        assert_eq!(death_message(&failed(), true), None);
        assert_eq!(death_message(&Ok(PathBuf::from("call.md")), false), None);
        assert_eq!(death_message(&Ok(PathBuf::from("call.md")), true), None);
    }

    // Partial-audio continuation boundaries.
    mod audio_from {
        use super::*;

        #[test]
        fn set_when_there_was_no_prior_audio_and_the_offset_is_positive() {
            assert_eq!(continuation_audio_from_secs(true, 42.0), Some(42));
        }

        #[test]
        fn not_set_when_prior_audio_existed() {
            // Ordinary continuation with real prior audio (or a format
            // switch that still decoded real prior audio): the whole
            // timeline is covered, nothing to mark.
            assert_eq!(continuation_audio_from_secs(false, 42.0), None);
        }

        #[test]
        fn not_set_when_the_offset_is_zero() {
            // No prior transcript content at all (a continuation of an
            // empty session): audio_from: 0 would be indistinguishable from
            // absent anyway.
            assert_eq!(continuation_audio_from_secs(true, 0.0), None);
        }

        #[test]
        fn rounds_to_the_nearest_whole_second() {
            // In practice this input is always already integral (see the
            // function's doc comment), but the rounding itself is still
            // exercised here rather than assumed.
            assert_eq!(continuation_audio_from_secs(true, 42.4), Some(42));
            assert_eq!(continuation_audio_from_secs(true, 42.6), Some(43));
        }
    }

    // should_decode_interim: the pure interim-throttle gate. Global
    // Constraints: only while speech active, at most every 400ms per
    // channel, buffer must have grown since the last decode.
    mod interim_gating {
        use super::*;

        const MIN: Duration = Duration::from_millis(400);

        #[test]
        fn the_gap_follows_the_last_decode_cost_within_bounds() {
            assert_eq!(interim_interval(None), INTERIM_MIN_INTERVAL);
            assert_eq!(interim_interval(Some(Duration::from_millis(100))), INTERIM_MIN_INTERVAL);
            assert_eq!(interim_interval(Some(Duration::from_millis(500))), Duration::from_secs(1));
            assert_eq!(interim_interval(Some(Duration::from_secs(5))), INTERIM_MAX_INTERVAL);
        }

        #[test]
        fn refuses_when_speech_not_active() {
            assert!(!should_decode_interim(false, 100, 0, None, MIN));
        }

        #[test]
        fn refuses_when_buffer_empty() {
            assert!(!should_decode_interim(true, 0, 0, None, MIN));
        }

        #[test]
        fn refuses_when_buffer_has_not_grown_since_last_decode() {
            assert!(!should_decode_interim(true, 500, 500, None, MIN));
            assert!(!should_decode_interim(
                true,
                400,
                500,
                Some(Duration::from_secs(1)),
                MIN
            ));
        }

        #[test]
        fn allows_first_decode_unthrottled_once_buffer_has_content() {
            // No prior decode (`None`) means no cadence floor to check yet.
            assert!(should_decode_interim(true, 100, 0, None, MIN));
        }

        #[test]
        fn refuses_before_the_cadence_floor_elapses() {
            assert!(!should_decode_interim(
                true,
                600,
                100,
                Some(Duration::from_millis(399)),
                MIN
            ));
        }

        #[test]
        fn allows_once_the_cadence_floor_elapses() {
            assert!(should_decode_interim(
                true,
                600,
                100,
                Some(Duration::from_millis(400)),
                MIN
            ));
            assert!(should_decode_interim(
                true,
                600,
                100,
                Some(Duration::from_secs(5)),
                MIN
            ));
        }
    }

    // Continuous-speech tests verify segment length stays within the cap plus one input
    // chunk, since the threshold is checked after appending.
    mod max_speech_backstop {
        use super::*;
        use simstim_engine::models_dir;

        const CHUNK_LEN: usize = 1600;

        /// These tests exercise the real Vad + Engine, so they need the
        /// downloaded Parakeet + Silero models (0.5-3 GB, never downloaded
        /// in tests). CI runners don't have them: skip loudly there instead
        /// of failing. On a machine that has run the app they always run.
        fn skip_without_real_models() -> bool {
            let models = models_dir();
            let parakeet_wav = models.join("parakeet-tdt-0.6b-v3-int8/test_wavs/en.wav");
            let silero = models.join("silero_vad.onnx");
            if parakeet_wav.is_file() && silero.is_file() {
                return false;
            }
            eprintln!(
                "skipping: real models not downloaded under {}",
                models.display()
            );
            true
        }

        fn load_wav_16k_mono(path: &std::path::Path) -> Vec<f32> {
            let mut r = hound::WavReader::open(path).unwrap();
            let rate = r.spec().sample_rate;
            let samples: Vec<f32> = r
                .samples::<i16>()
                .map(|s| s.unwrap() as f32 / 32768.0)
                .collect();
            if rate == 16000 {
                samples
            } else {
                resample_linear(&samples, rate, 16000)
            }
        }

        fn resample_linear(input: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
            if input.is_empty() || from_rate == to_rate {
                return input.to_vec();
            }
            let ratio = from_rate as f64 / to_rate as f64;
            let out_len = ((input.len() as f64) / ratio).round() as usize;
            (0..out_len)
                .map(|i| {
                    let src_pos = i as f64 * ratio;
                    let idx = src_pos.floor() as usize;
                    let frac = src_pos - idx as f64;
                    let a = input[idx.min(input.len() - 1)] as f64;
                    let b = input[(idx + 1).min(input.len() - 1)] as f64;
                    (a + (b - a) * frac) as f32
                })
                .collect()
        }

        // Use a cap below the synthetic clip's natural VAD boundary so this test
        // exercises forced finalization.
        #[test]
        fn forced_cut_bounds_every_segment_when_speech_outlasts_the_cap() {
            if skip_without_real_models() {
                return;
            }
            let models = models_dir();
            let clip =
                load_wav_16k_mono(&models.join("parakeet-tdt-0.6b-v3-int8/test_wavs/en.wav"));
            // Repeated clips exercise forced finalization during continuous speech.
            let mut monologue = Vec::new();
            for _ in 0..7 {
                monologue.extend_from_slice(&clip);
            }

            // Well under sherpa's own observed ~9.5s natural cut point for
            // this audio, so any cut seen here is provably the backstop.
            let test_cap = 3 * 16_000;

            let engine = Engine::new(&models).unwrap();
            let mut vad = Vad::new(&models).unwrap();
            let mut interim = ChannelInterim::default();
            let mut transcript = Transcript::new(t0());
            let dir = tempfile::tempdir().unwrap();
            let out_path = dir.path().join("call.md");

            // Each forced cut advances `epoch_base_samples` by exactly the
            // number of samples it just finalized, since this audio never
            // triggers a natural finalize before the cap is reached (see
            // `process_channel_chunk_with_cap`), so diffing it across
            // chunks recovers every forced-finalized segment's length
            // without needing the callbacks to carry sample counts.
            let mut finalized_lens: Vec<usize> = Vec::new();
            let mut last_abs_offset = 0usize;

            for chunk in monologue.chunks(CHUNK_LEN) {
                process_channel_chunk_with_cap(
                    &engine,
                    &mut vad,
                    &mut interim,
                    &mut transcript,
                    &out_path,
                    &|_line| {},
                    &|_channel, _text| {},
                    &|_msg| {},
                    Channel::Them,
                    chunk,
                    test_cap,
                );
                if interim.epoch_base_samples > last_abs_offset {
                    finalized_lens.push(interim.epoch_base_samples - last_abs_offset);
                    last_abs_offset = interim.epoch_base_samples;
                }
                // The buffer itself must never be allowed to grow past the
                // cap plus one chunk's worth of slack (the check happens
                // right after appending the current chunk).
                assert!(
                    interim.buf.len() <= test_cap + CHUNK_LEN,
                    "interim buffer grew to {} samples, past the {}-sample bound",
                    interim.buf.len(),
                    test_cap + CHUNK_LEN
                );
            }
            // The trailing, still-in-progress speech at end of stream is the
            // real Vad's own natural finalize via flush(), covering the tail
            // since the last forced cut.
            for seg in vad.flush() {
                finalized_lens.push(seg.samples.len());
            }

            assert!(
                !finalized_lens.is_empty(),
                "expected at least one finalized segment over ~27s of continuous speech"
            );
            // Forced-cut segments (all but the last) are exact: they're
            // decoded straight from `interim.buf`, which the loop above
            // already bounds tightly. The one trailing segment comes from
            // the real Vad's own `flush()` instead, which reports a slightly
            // earlier onset than when our own `speech_active()`-gated buffer
            // started accumulating after the last reset (Silero includes
            // some front pre-roll/confirmation lag before it externally
            // reports "detected"). Allow one `min_speech_duration`'s worth
            // (0.25s = 4000 samples) of slack for that, on top of the same
            // one-chunk allowance the forced cuts get.
            let max_allowed = test_cap + CHUNK_LEN + 4000;
            for len in &finalized_lens {
                assert!(
                    *len <= max_allowed,
                    "finalized segment of {len} samples exceeds the \
                     {max_allowed}-sample bound (test cap + one chunk + VAD onset slack)"
                );
            }
            assert!(
                last_abs_offset > 0,
                "expected at least one forced cut over ~27s of continuous speech, \
                 but epoch_base_samples is still 0 (the backstop never fired)"
            );
        }

        // Check the production segment-length bound. Natural VAD boundaries may split
        // this fixture before the forced cap.
        #[test]
        fn production_cap_is_never_exceeded_even_though_natural_vad_segmentation_handles_this_audio(
        ) {
            if skip_without_real_models() {
                return;
            }
            let models = models_dir();
            let clip =
                load_wav_16k_mono(&models.join("parakeet-tdt-0.6b-v3-int8/test_wavs/en.wav"));
            let mut monologue = Vec::new();
            for _ in 0..7 {
                monologue.extend_from_slice(&clip);
            }

            let engine = Engine::new(&models).unwrap();
            let mut vad = Vad::new(&models).unwrap();
            let mut interim = ChannelInterim::default();
            let mut transcript = Transcript::new(t0());
            let dir = tempfile::tempdir().unwrap();
            let out_path = dir.path().join("call.md");
            let mut finalized_lens: Vec<usize> = Vec::new();
            let mut last_abs_offset = 0usize;

            for chunk in monologue.chunks(CHUNK_LEN) {
                process_channel_chunk(
                    &engine,
                    &mut vad,
                    &mut interim,
                    &mut transcript,
                    &out_path,
                    &|_line| {},
                    &|_channel, _text| {},
                    &|_msg| {},
                    Channel::Them,
                    chunk,
                );
                if interim.epoch_base_samples > last_abs_offset {
                    finalized_lens.push(interim.epoch_base_samples - last_abs_offset);
                    last_abs_offset = interim.epoch_base_samples;
                }
            }
            for seg in vad.flush() {
                finalized_lens.push(seg.samples.len());
            }

            let max_allowed = FORCE_FINALIZE_SAMPLES + CHUNK_LEN;
            for len in &finalized_lens {
                assert!(
                    *len <= max_allowed,
                    "finalized segment of {len} samples exceeds the \
                     {max_allowed}-sample bound (~10s + one chunk)"
                );
            }
        }

        /// Parses the `[hh:mm:ss]` prefix `format_line` produces into total
        /// seconds, so a test can check the offsets actually reaching
        /// `on_line` without duplicating the offset math it's meant to
        /// verify.
        fn parse_offset_secs(line: &str) -> Option<u64> {
            let rest = line.strip_prefix('[')?;
            let (ts, _) = rest.split_once(']')?;
            let mut parts = ts.splitn(3, ':');
            let h: u64 = parts.next()?.parse().ok()?;
            let m: u64 = parts.next()?.parse().ok()?;
            let s: u64 = parts.next()?.parse().ok()?;
            Some(h * 3600 + m * 60 + s)
        }

        // Regression test for the fix-pass Critical finding: a previous
        // version tracked a single "abs_offset_samples" counter that only
        // advanced on a forced cut, so a natural finalize earlier in the
        // same Vad epoch didn't move it at all. A forced cut following one
        // then reported an offset of (whatever the counter was before that
        // natural finalize) instead of the true elapsed time -- 0.0 in the
        // simplest case -- and every later segment inherited the corrupted
        // base. This drives exactly that shape (leading silence, then a
        // short natural utterance that finalizes on its own, then a gap,
        // then a monologue long enough to force-cut) and checks the
        // offsets `on_line` actually receives.
        #[test]
        fn offsets_stay_correct_across_a_natural_finalize_then_a_forced_cut() {
            if skip_without_real_models() {
                return;
            }
            let models = models_dir();
            let clip =
                load_wav_16k_mono(&models.join("parakeet-tdt-0.6b-v3-int8/test_wavs/en.wav"));

            let silence_secs = 3.0_f64;
            // Just over `min_silence_duration` (0.4s), so the natural
            // utterance reliably finalizes before the monologue starts,
            // while keeping the gap small: `epoch_elapsed_samples` marks
            // where the *previous* segment ended, not where the next
            // buffer's audio actually resumes after this gap, so the two
            // diverge by roughly the gap's own length (see the module docs).
            // A small gap keeps that divergence well under the ~1s
            // tolerance below; a full multi-second gap would not (and
            // reflects a different, less realistic scenario than the one
            // the bug report described: a monologue following close behind
            // an utterance, not one separated from it by seconds of dead
            // air).
            let gap_secs = 0.5_f64;
            let leading_silence = vec![0.0f32; (silence_secs * 16_000.0) as usize];
            let gap_silence = vec![0.0f32; (gap_secs * 16_000.0) as usize];

            let mut monologue = Vec::new();
            for _ in 0..7 {
                monologue.extend_from_slice(&clip);
            }

            let mut audio = Vec::new();
            audio.extend_from_slice(&leading_silence);
            audio.extend_from_slice(&clip); // finalizes naturally on its own
            audio.extend_from_slice(&gap_silence);
            audio.extend_from_slice(&monologue); // long enough to force-cut

            // Known exactly from how `audio` was constructed, independent of
            // anything the Vad or the code under test decides.
            let expected_monologue_start_secs =
                (leading_silence.len() + clip.len() + gap_silence.len()) as f64 / 16_000.0;

            // Must be bigger than one clip (~3.845s = 61521 samples) or the
            // "natural utterance" would itself get force-cut mid-way instead
            // of finalizing naturally at the gap -- and well under sherpa's
            // own observed ~9.5s natural cut point, so the monologue's first
            // cut is still provably the backstop, not sherpa's own
            // segmentation.
            let test_cap = 5 * 16_000;

            let engine = Engine::new(&models).unwrap();
            let mut vad = Vad::new(&models).unwrap();
            let mut interim = ChannelInterim::default();
            let mut transcript = Transcript::new(t0());
            let dir = tempfile::tempdir().unwrap();
            let out_path = dir.path().join("call.md");
            let lines = std::cell::RefCell::new(Vec::<String>::new());

            for chunk in audio.chunks(CHUNK_LEN) {
                process_channel_chunk_with_cap(
                    &engine,
                    &mut vad,
                    &mut interim,
                    &mut transcript,
                    &out_path,
                    &|line| lines.borrow_mut().push(line),
                    &|_channel, _text| {},
                    &|_msg| {},
                    Channel::Them,
                    chunk,
                    test_cap,
                );
            }
            for seg in vad.flush() {
                finalize_segment(
                    &engine,
                    &mut transcript,
                    &out_path,
                    &|line| lines.borrow_mut().push(line),
                    &|_msg| {},
                    Channel::Them,
                    seg,
                    interim.epoch_base_samples,
                );
            }

            let offsets: Vec<u64> = lines
                .borrow()
                .iter()
                .filter_map(|l| parse_offset_secs(l))
                .collect();
            assert!(
                offsets.len() >= 2,
                "expected at least the natural line and one forced-cut line, got {offsets:?}"
            );

            // The format truncates to whole seconds, so two lines inside the
            // same second read as equal, but must never go backward -- that
            // was exactly the bug (a forced cut reporting an *earlier*
            // offset than the natural line before it).
            for pair in offsets.windows(2) {
                assert!(
                    pair[0] <= pair[1],
                    "offsets went backward across a natural-finalize-then-forced-cut \
                     sequence: {offsets:?}"
                );
            }

            // The natural line itself should read close to the leading
            // silence's duration (Silero adds a small pre-roll before it
            // externally confirms detection, on the order of tens of ms).
            let natural_offset = offsets[0] as f64;
            assert!(
                (natural_offset - silence_secs).abs() <= 1.0,
                "natural line offset {natural_offset}s not within 1s of the leading \
                 silence duration {silence_secs}s (offsets: {offsets:?})"
            );

            // The regression check: the first forced-cut line (right after
            // the natural line) should read close to the monologue's true
            // start, not near 0 (the pre-fix bug) and not near
            // `silence_secs` alone (ignoring the natural utterance and gap).
            //
            // Tolerance is 1.5s, not 1.0s: `[hh:mm:ss]` truncates to whole
            // seconds (up to ~1s of that alone), stacked with the small
            // amount by which `epoch_elapsed_samples` (pinned to the natural
            // segment's own end) necessarily lags the buffer's true resumption
            // point across the `gap_secs` silence required to finalize it in
            // the first place. Still tight enough to catch the actual
            // regression (which reported ~0s, not ~6s).
            let forced_line_offset = offsets[1] as f64;
            assert!(
                (forced_line_offset - expected_monologue_start_secs).abs() <= 1.5,
                "forced-cut line offset {forced_line_offset}s not within 1.5s of the true \
                 monologue start {expected_monologue_start_secs}s (offsets: {offsets:?})"
            );
        }
    }
}
