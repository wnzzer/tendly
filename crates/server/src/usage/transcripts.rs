//! Finding the clients' transcripts and reading them, each file only from
//! where it was last read, into de-duplicated calls.

use super::*;
use std::ops::{Range, RangeBounds};

/// One model call, with its tokens split the way prices are.
#[derive(Debug, Clone)]
pub(crate) struct Call {
    pub(crate) at: i64,
    pub(crate) provider: ProviderKind,
    pub(crate) model: Arc<str>,
    /// The client's own conversation id.
    pub(crate) conversation: Arc<str>,
    pub(crate) cwd: Arc<str>,
    /// Set when the file sits in a Tendly session's own client home.
    pub(crate) home_session: Option<Arc<str>>,
    /// Claude logs a reply more than once; one key per real call.
    pub(crate) dedupe: Option<Arc<str>>,
    pub(crate) tokens: Tokens,
    /// A message the person sent, rather than a model call: it counts toward
    /// messages and activity, never tokens.
    pub(crate) user: bool,
    /// From the request leaving to the last of the reply arriving, where the
    /// client logs both ends.
    pub(crate) duration_ms: Option<u64>,
    pub(crate) outcome: Outcome,
}

/// Whether a request got its answer, as far as its client's logs tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The client logs no failed request (Codex), so its answers prove no
    /// rate; and a reply the person stopped is not the endpoint failing.
    Unlogged,
    Answered,
    /// The request ended in an error, after whatever retries the client made.
    Failed,
    /// One attempt failed and the client tried again: not a call of its own.
    Retried,
}

pub(crate) fn number(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

pub(crate) fn timestamp(value: &Value) -> Option<i64> {
    timestamp_ms(value).map(|at| at.div_euclid(1000))
}

pub(crate) fn timestamp_ms(value: &Value) -> Option<i64> {
    DateTime::parse_from_rfc3339(value.get("timestamp")?.as_str()?)
        .ok()
        .map(|at| at.timestamp_millis())
}

/// What a file has given so far, and where to continue.
pub(crate) struct FileState {
    len: u64,
    modified: Option<SystemTime>,
    offset: u64,
    pub(crate) calls: Vec<Call>,
    pub(crate) codex_readings: Vec<CodexReading>,
    /// For a client that states its model, conversation and directory once,
    /// then counts: what it stated, and its running total.
    pub(crate) stated_model: Arc<str>,
    pub(crate) stated_conversation: Arc<str>,
    pub(crate) stated_cwd: Arc<str>,
    pub(crate) stated_total: u64,
    /// When each request a client logged on its own line left, in
    /// milliseconds, by the id its reply refers back to.
    pub(crate) request_starts: HashMap<Arc<str>, i64>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct Source {
    provider: ProviderKind,
    file: PathBuf,
    pub(crate) home_session: Option<Arc<str>>,
}

pub(crate) fn empty() -> Arc<str> {
    Arc::from("")
}

/// Read what the file has gained since last time; start over if it shrank.
/// Returns whether call positions, timestamps or de-duplication keys changed.
fn refresh(source: &Source, state: &mut FileState) -> bool {
    let Some(client) = crate::adapters::adapter(source.provider) else {
        return false;
    };
    if client.transcript_file_extension().is_some() {
        return refresh_whole(client, source, state);
    }
    let Ok(metadata) = std::fs::metadata(&source.file) else {
        return false;
    };
    let modified = metadata.modified().ok();
    if metadata.len() == state.len && modified == state.modified {
        return false;
    }
    let replaced = metadata.len() < state.offset;
    if replaced {
        *state = new_state();
    }
    let Ok(mut file) = File::open(&source.file) else {
        return replaced;
    };
    if file.seek(SeekFrom::Start(state.offset)).is_err() {
        return replaced;
    }
    let old_count = state.calls.len();
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    loop {
        line.clear();
        let Ok(read) = reader.read_line(&mut line) else {
            break;
        };
        // A line still being written waits for the next read.
        if read == 0 || !line.ends_with('\n') {
            break;
        }
        state.offset += read as u64;
        client.read_transcript_line(&line, source, state);
    }
    state.len = metadata.len();
    state.modified = modified;
    replaced || state.calls.len() != old_count
}

/// A file read whole, again whenever it or its write-ahead log changes: a
/// SQLite database takes new rows into `-wal` long before the file itself.
fn refresh_whole(
    client: &dyn crate::adapters::ClientAdapter,
    source: &Source,
    state: &mut FileState,
) -> bool {
    let Ok(metadata) = std::fs::metadata(&source.file) else {
        return false;
    };
    let mut wal = source.file.clone().into_os_string();
    wal.push("-wal");
    let log = std::fs::metadata(&wal).ok();
    let len = metadata.len() + log.as_ref().map_or(0, |log| log.len());
    let modified = metadata
        .modified()
        .ok()
        .max(log.and_then(|log| log.modified().ok()));
    if len == state.len && modified == state.modified {
        return false;
    }
    *state = new_state();
    client.read_transcript_file(&source.file, source, state);
    state.len = len;
    state.modified = modified;
    true
}

#[cfg(test)]
pub(crate) fn test_source(provider: ProviderKind) -> Source {
    Source {
        provider,
        file: PathBuf::from("test.jsonl"),
        home_session: None,
    }
}
#[cfg(test)]
pub(crate) fn test_state() -> FileState {
    new_state()
}

fn new_state() -> FileState {
    FileState {
        len: 0,
        modified: None,
        offset: 0,
        calls: Vec::new(),
        codex_readings: Vec::new(),
        stated_model: empty(),
        stated_conversation: empty(),
        stated_cwd: empty(),
        stated_total: 0,
        request_starts: HashMap::new(),
    }
}

pub(crate) fn jsonl_files(root: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    files_with(root, "jsonl", out, depth);
}

fn files_with(root: &Path, extension: &str, out: &mut Vec<PathBuf>, depth: usize) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && depth > 0 {
            files_with(&path, extension, out, depth - 1);
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == extension) {
            out.push(path);
        }
    }
}

/// Every transcript under the given client homes. A home is a Claude config
/// directory (projects/) or a Codex home (sessions/, archived_sessions/), or both.
fn sources(homes: &[Home]) -> Vec<Source> {
    let mut seen = HashSet::new();
    let mut sources = Vec::new();
    for (home, session) in homes {
        let home = dunce::canonicalize(home).unwrap_or_else(|_| home.clone());
        if !seen.insert(home.clone()) {
            continue;
        }
        let transcripts = crate::adapters::all().flat_map(|client| {
            client
                .transcripts()
                .iter()
                .map(move |(subdir, depth)| (client, *subdir, *depth))
        });
        for (client, subdir, depth) in transcripts {
            let provider = client.kind();
            let extension = client.transcript_file_extension().unwrap_or("jsonl");
            let mut files = Vec::new();
            files_with(&home.join(subdir), extension, &mut files, depth);
            sources.extend(files.into_iter().map(|file| Source {
                provider,
                file,
                home_session: session.clone(),
            }));
        }
    }
    sources
}

/// Read state by client and file: two clients keep transcripts under the same
/// directory name (Codex's and Pi's `sessions/`), so one file is read once per
/// client, each from where that client's reader left off.
type Files = HashMap<(ProviderKind, PathBuf), FileState>;

#[derive(Default)]
struct Cache {
    files: Files,
    report: Option<ReportIndex>,
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn refresh_sources(sources: &[Source], cache: &mut Cache) {
    let mut unread = Vec::new();
    let mut queued = HashSet::new();
    for source in sources {
        match cache.files.get_mut(&(source.provider, source.file.clone())) {
            Some(state) => {
                if refresh(source, state) {
                    cache.report = None;
                }
            }
            None if queued.insert((source.provider, &source.file)) => unread.push(source),
            None => {}
        }
    }
    if unread.is_empty() {
        return;
    }
    cache.report = None;
    let read = |source: &&Source| {
        let mut state = new_state();
        refresh(source, &mut state);
        ((source.provider, source.file.clone()), state)
    };
    // Parse batches of newly discovered files concurrently on a cold start.
    // Ordinary appends are handled above and start no threads.
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4);
    let size = unread.len().div_ceil(workers).max(32);
    let mut batches = unread.chunks(size);
    let first = batches.next().unwrap();
    std::thread::scope(|scope| {
        let workers: Vec<_> = batches
            .map(|batch| scope.spawn(move || batch.iter().map(read).collect::<Vec<_>>()))
            .collect();
        cache.files.extend(first.iter().map(read));
        for worker in workers {
            cache
                .files
                .extend(worker.join().expect("usage transcript reader"));
        }
    });
}

#[derive(Default)]
struct TranscriptRange {
    bounds: Option<(i64, i64)>,
    duplicates: Vec<usize>,
}

/// One entry per source, in discovery order. Cache the original first-copy
/// decision for duplicate replies even when their timestamps disagree.
struct ReportIndex {
    sources: Vec<Source>,
    ranges: Vec<TranscriptRange>,
}

impl ReportIndex {
    fn new(sources: Vec<Source>, files: &Files) -> Self {
        let mut seen = HashSet::new();
        let ranges = sources
            .iter()
            .map(|source| {
                let mut range = TranscriptRange::default();
                for (index, call) in files[&(source.provider, source.file.clone())]
                    .calls
                    .iter()
                    .enumerate()
                {
                    if call.dedupe.as_deref().is_some_and(|key| !seen.insert(key)) {
                        range.duplicates.push(index);
                    } else {
                        let (first, last) = range.bounds.unwrap_or((call.at, call.at));
                        range.bounds = Some((first.min(call.at), last.max(call.at)));
                    }
                }
                range
            })
            .collect();
        Self { sources, ranges }
    }

    fn calls(&self, files: &Files, times: Range<i64>) -> Vec<Call> {
        let mut calls = Vec::new();
        for (source, range) in self.sources.iter().zip(&self.ranges) {
            if !range
                .bounds
                .is_some_and(|(first, last)| first < times.end && last >= times.start)
            {
                continue;
            }
            let mut duplicates = range.duplicates.iter().copied().peekable();
            let state = &files[&(source.provider, source.file.clone())];
            for (index, call) in state.calls.iter().enumerate() {
                if duplicates.next_if_eq(&index).is_none() && times.contains(&call.at) {
                    calls.push(call.clone());
                }
            }
        }
        calls
    }
}

fn report_index(cache: &mut Cache, sources: Vec<Source>) -> (&ReportIndex, &Files) {
    refresh_sources(&sources, cache);
    let Cache { files, report } = cache;
    if report.as_ref().is_none_or(|index| index.sources != sources) {
        *report = Some(ReportIndex::new(sources, files));
    }
    (report.as_ref().unwrap(), files)
}

pub(super) fn warm_transcripts(homes: &[Home]) {
    let sources = sources(homes);
    report_index(&mut cache().lock().expect("usage cache"), sources);
}

pub(super) fn collect_report(homes: &[Home], times: Range<i64>) -> Vec<Call> {
    if times.is_empty() {
        return Vec::new();
    }
    let sources = sources(homes);
    let mut cache = cache().lock().expect("usage cache");
    let (index, files) = report_index(&mut cache, sources);
    index.calls(files, times)
}

/// Keep only the requested times, after choosing the first occurrence of each
/// event. Copies from other transcripts may give the same event a different time.
#[cfg(test)]
pub(super) fn collect(homes: &[Home], times: impl RangeBounds<i64>) -> Vec<Call> {
    collect_for_allowance(homes, times, i64::MAX).0
}

pub(super) fn collect_for_allowance(
    homes: &[Home],
    times: impl RangeBounds<i64>,
    readings_from: i64,
) -> (Vec<Call>, Vec<CodexReading>) {
    let sources = sources(homes);
    let mut cache = cache().lock().expect("usage cache");
    refresh_sources(&sources, &mut cache);
    let mut calls = Vec::new();
    let mut readings = Vec::new();
    let mut seen = HashSet::new();
    for Source { provider, file, .. } in sources {
        let state = &cache.files[&(provider, file)];
        readings.extend(
            state
                .codex_readings
                .iter()
                .filter(|reading| reading.at >= readings_from && times.contains(&reading.at))
                .cloned(),
        );
        for call in &state.calls {
            if let Some(key) = call.dedupe.as_deref()
                && !seen.insert(key)
            {
                continue;
            }
            if times.contains(&call.at) {
                calls.push(call.clone());
            }
        }
    }
    (calls, readings)
}

/// A client home, and the Tendly session it belongs to when it is one's own.
pub(super) type Home = (PathBuf, Option<Arc<str>>);
