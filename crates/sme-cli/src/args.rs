// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Typed parser for FFmpeg-style command lines (CLI-01, CLI-R2): global options, inputs with their options, outputs
//! with their options. Stream specifiers are typed values, filter graphs stay text. Nothing is executed. An option
//! that is not in the table, a missing value, or a specifier outside the subset is an error: the caller then hands
//! the whole command to the fallback (E-03) instead of guessing.
//!
//! Grouping follows CLI-R2 §2: global options may appear anywhere; per-file options collect until `-i <url>` (they
//! belong to that input) or a positional URL (they belong to that output); options left over at the end are an error.

use crate::stream_spec::{SpecError, StreamSpec};
use std::fmt;

/// Which program's command line is parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    /// `ffmpeg`: groups, inputs and outputs.
    Ffmpeg,
    /// `ffprobe`: options plus one input.
    Ffprobe,
}

/// The target of a `-map` (CLI-R2 §4, §8 `MapArg`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapSource {
    /// `<file>` or `<file>:<specifier>`.
    Stream {
        /// Input file index.
        file: u32,
        /// Specifier after the file index; `None` means every stream.
        spec: Option<StreamSpec>,
    },
    /// A filter graph output label `[label]`.
    Label(String),
}

/// A parsed `-map` argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapArg {
    /// A leading `-`: exclude instead of include.
    pub negative: bool,
    /// What is mapped.
    pub source: MapSource,
    /// A trailing `?`: ignore when absent.
    pub optional: bool,
}

/// The value of an option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptValue {
    /// A flag without value (`-y`).
    None,
    /// Text as given.
    Text(String),
    /// A filter graph, kept as text (`-vf`, `-af`, `-filter_complex`).
    Filter(String),
    /// A `-map` argument.
    Map(MapArg),
}

/// One option as written: name without the dash and without the stream specifier, the specifier, the value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opt {
    /// Option name (`codec`, `hls_time`).
    pub name: String,
    /// Stream specifier after the first colon of the written name (`-codec:v:0` has `v:0`).
    pub spec: Option<StreamSpec>,
    /// The value.
    pub value: OptValue,
}

/// An input: its URL and the options written before its `-i`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    /// The input URL or path as given.
    pub url: String,
    /// Options of this input.
    pub options: Vec<Opt>,
}

/// An output: its URL and the options written before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// The output URL or path as given (`-` is standard output).
    pub url: String,
    /// Options of this output.
    pub options: Vec<Opt>,
}

/// A parsed command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandLine {
    /// Which program the options belong to.
    pub program: Program,
    /// Global options, in order of appearance (for ffprobe: all its options).
    pub global: Vec<Opt>,
    /// Inputs in order.
    pub inputs: Vec<Input>,
    /// Outputs in order (always empty for ffprobe).
    pub outputs: Vec<Output>,
    /// Per-file options after the last file. Always empty from [`parse`]; [`parse_fragment`] keeps them.
    pub trailing: Vec<Opt>,
}

/// Why a command line is not parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// An option that is not in SME's table.
    UnknownOption(String),
    /// An option that needs a value is the last argument.
    MissingValue(String),
    /// A stream specifier outside the subset.
    InvalidSpecifier(SpecError),
    /// A specifier on an option that does not take one.
    SpecifierNotAllowed(String),
    /// A `-map` argument outside the subset or malformed.
    InvalidMap(String),
    /// Per-file options after the last file.
    TrailingOptions,
    /// An ffprobe command line with no input, or with more than one.
    InputCount(usize),
    /// The first argument does not name `ffmpeg` or `ffprobe`.
    UnknownProgram,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownOption(name) => write!(f, "unknown option {name:?}"),
            Self::MissingValue(name) => write!(f, "option {name:?} has no value"),
            Self::InvalidSpecifier(err) => err.fmt(f),
            Self::SpecifierNotAllowed(name) => write!(f, "option {name:?} takes no stream specifier"),
            Self::InvalidMap(text) => write!(f, "unsupported -map argument {text:?}"),
            Self::TrailingOptions => write!(f, "options after the last file"),
            Self::InputCount(n) => write!(f, "expected exactly one input, found {n}"),
            Self::UnknownProgram => write!(f, "the program is not ffmpeg or ffprobe"),
        }
    }
}

/// Longest option name `SME_REPORT` repeats (a name longer than any real option is cut).
const MAX_REPORTED_OPTION: usize = 40;

/// An option name as `SME_REPORT` writes it (`-hls_time`): characters outside an option name's alphabet are dropped and
/// the name is cut at [`MAX_REPORTED_OPTION`] characters, so no value, path or URL can reach the report (Stratos D-25).
pub(crate) fn reported_option(text: &str) -> String {
    let text = text.strip_prefix('-').unwrap_or(text);
    let kept: String = text
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '-'))
        .take(MAX_REPORTED_OPTION)
        .collect();
    format!("-{kept}")
}

impl ParseError {
    /// Where parsing stopped, for `SME_REPORT`: the option name only, never a value, a path or a URL (Stratos D-25).
    /// Characters outside an option name's alphabet are dropped and the name is cut at 40 characters.
    pub fn stopped_at(&self) -> String {
        let name = reported_option;
        match self {
            Self::UnknownOption(written) => format!("unknown option {}", name(written)),
            Self::MissingValue(option) => format!("missing value for {}", name(option)),
            Self::InvalidSpecifier(_) => "unsupported stream specifier".to_owned(),
            Self::SpecifierNotAllowed(option) => format!("stream specifier on {}", name(option)),
            Self::InvalidMap(_) => "unsupported -map argument".to_owned(),
            Self::TrailingOptions => "options after the last file".to_owned(),
            Self::InputCount(_) => "input count".to_owned(),
            Self::UnknownProgram => "unknown program".to_owned(),
        }
    }
}

impl std::error::Error for ParseError {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Global,
    PerFile,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Flag,
    Text,
    Filter,
    Map,
}

struct Def {
    name: &'static str,
    scope: Scope,
    kind: Kind,
    per_stream: bool,
}

const fn def(name: &'static str, scope: Scope, kind: Kind, per_stream: bool) -> Def {
    Def {
        name,
        scope,
        kind,
        per_stream,
    }
}

use Kind::{Filter, Flag, Map, Text};
use Scope::{Global, PerFile};

/// The ffmpeg options of CLI-R2 §8 and of the argument families in the CLI-01 vectors (R1.3). One row per option.
const FFMPEG_OPTIONS: &[Def] = &[
    // Global (CLI-R2 §2.1: no OPT_PERFILE).
    def("y", Global, Flag, false),
    def("n", Global, Flag, false),
    def("hide_banner", Global, Flag, false),
    def("nostats", Global, Flag, false),
    def("benchmark", Global, Flag, false),
    def("stdin", Global, Flag, false),
    def("nostdin", Global, Flag, false),
    def("v", Global, Text, false),
    def("loglevel", Global, Text, false),
    def("filter_complex", Global, Filter, false),
    def("init_hw_device", Global, Text, false),
    def("filter_hw_device", Global, Text, false),
    def("progress", Global, Text, false),
    def("stats_period", Global, Text, false),
    // Per file, input side.
    def("ss", PerFile, Text, false),
    def("to", PerFile, Text, false),
    def("t", PerFile, Text, false),
    def("re", PerFile, Flag, false),
    def("readrate", PerFile, Text, false),
    def("copyts", PerFile, Flag, false),
    def("start_at_zero", PerFile, Flag, false),
    def("accurate_seek", PerFile, Flag, false),
    def("analyzeduration", PerFile, Text, false),
    def("probesize", PerFile, Text, false),
    def("fflags", PerFile, Text, false),
    def("rtsp_transport", PerFile, Text, false),
    def("protocol_whitelist", PerFile, Text, false),
    def("sub_charenc", PerFile, Text, false),
    def("flush_packets", PerFile, Text, false),
    def("dump_attachment", PerFile, Text, true),
    def("hwaccel", PerFile, Text, true),
    def("hwaccel_device", PerFile, Text, true),
    def("hwaccel_output_format", PerFile, Text, true),
    def("hwaccel_flags", PerFile, Text, true),
    def("noautorotate", PerFile, Flag, false),
    // Per file, either side or output side.
    def("f", PerFile, Text, false),
    def("safe", PerFile, Text, false),
    def("threads", PerFile, Text, true),
    def("c", PerFile, Text, true),
    def("codec", PerFile, Text, true),
    def("acodec", PerFile, Text, false),
    def("vcodec", PerFile, Text, false),
    def("scodec", PerFile, Text, false),
    def("b", PerFile, Text, true),
    def("maxrate", PerFile, Text, true),
    def("bufsize", PerFile, Text, true),
    def("r", PerFile, Text, true),
    def("ac", PerFile, Text, true),
    def("ar", PerFile, Text, true),
    def("frames", PerFile, Text, true),
    def("vframes", PerFile, Text, false),
    def("pix_fmt", PerFile, Text, true),
    def("output_ts_offset", PerFile, Text, false),
    def("ab", PerFile, Text, false),
    def("tag", PerFile, Text, true),
    def("profile", PerFile, Text, true),
    def("level", PerFile, Text, true),
    def("preset", PerFile, Text, true),
    def("crf", PerFile, Text, true),
    def("rc", PerFile, Text, true),
    def("quality", PerFile, Text, true),
    def("low_power", PerFile, Text, true),
    def("prio_speed", PerFile, Text, true),
    def("async_depth", PerFile, Text, true),
    def("bsf", PerFile, Text, true),
    def("flags", PerFile, Text, true),
    def("force_key_frames", PerFile, Text, true),
    def("sc_threshold", PerFile, Text, true),
    def("x264opts", PerFile, Text, true),
    def("x265-params", PerFile, Text, true),
    def("svtav1-params", PerFile, Text, true),
    def("strict", PerFile, Text, true),
    def("only_first_vframe", PerFile, Text, false),
    def("map", PerFile, Map, false),
    def("map_metadata", PerFile, Text, false),
    def("map_chapters", PerFile, Text, false),
    def("vf", PerFile, Filter, false),
    def("af", PerFile, Filter, false),
    def("vn", PerFile, Flag, false),
    def("an", PerFile, Flag, false),
    def("sn", PerFile, Flag, false),
    def("dn", PerFile, Flag, false),
    def("avoid_negative_ts", PerFile, Text, false),
    def("max_muxing_queue_size", PerFile, Text, false),
    def("max_delay", PerFile, Text, false),
    def("movflags", PerFile, Text, false),
    def("start_number", PerFile, Text, false),
    def("hls_time", PerFile, Text, false),
    def("hls_list_size", PerFile, Text, false),
    def("hls_segment_type", PerFile, Text, false),
    def("hls_fmp4_init_filename", PerFile, Text, false),
    def("hls_segment_filename", PerFile, Text, false),
    def("hls_playlist_type", PerFile, Text, false),
    def("hls_segment_options", PerFile, Text, false),
    def("hls_base_url", PerFile, Text, false),
];

/// The ffprobe options of the CLI-01 vectors (R1.3 §5.1, §5.2). All are global to the single input.
const FFPROBE_OPTIONS: &[Def] = &[
    def("v", Global, Text, false),
    def("loglevel", Global, Text, false),
    def("hide_banner", Global, Flag, false),
    def("threads", Global, Text, false),
    def("f", Global, Text, false),
    def("safe", Global, Text, false),
    def("analyzeduration", Global, Text, false),
    def("probesize", Global, Text, false),
    def("fflags", Global, Text, false),
    def("protocol_whitelist", Global, Text, false),
    def("print_format", Global, Text, false),
    def("of", Global, Text, false),
    def("show_streams", Global, Flag, false),
    def("show_chapters", Global, Flag, false),
    def("show_format", Global, Flag, false),
    def("show_packets", Global, Flag, false),
    def("show_frames", Global, Flag, false),
    def("show_entries", Global, Text, false),
    def("select_streams", Global, Text, false),
    def("skip_frame", Global, Text, false),
];

fn table(program: Program) -> &'static [Def] {
    match program {
        Program::Ffmpeg => FFMPEG_OPTIONS,
        Program::Ffprobe => FFPROBE_OPTIONS,
    }
}

/// Parses a `-map` argument: `[-]<file>[:<specifier>][?]` or `[-][label][?]`.
pub fn parse_map(text: &str) -> Result<MapArg, ParseError> {
    let bad = || ParseError::InvalidMap(text.to_owned());
    let (negative, rest) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (rest, optional) = match rest.strip_suffix('?') {
        Some(rest) => (rest, true),
        None => (rest, false),
    };
    if let Some(label) = rest.strip_prefix('[') {
        let label = label
            .strip_suffix(']')
            .filter(|l| !l.is_empty() && !l.contains(']'))
            .ok_or_else(bad)?;
        return Ok(MapArg {
            negative,
            source: MapSource::Label(label.to_owned()),
            optional,
        });
    }
    let (file, spec) = match rest.split_once(':') {
        Some((file, spec)) => (file, Some(StreamSpec::parse(spec).map_err(|_| bad())?)),
        None => (rest, None),
    };
    if file.is_empty() || !file.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let file = file.parse().map_err(|_| bad())?;
    Ok(MapArg {
        negative,
        source: MapSource::Stream { file, spec },
        optional,
    })
}

fn lookup(program: Program, written: &str) -> Result<(&'static Def, Option<StreamSpec>), ParseError> {
    let (name, spec_text) = match written.split_once(':') {
        Some((name, spec)) => (name, Some(spec)),
        None => (written, None),
    };
    let def = table(program)
        .iter()
        .find(|d| d.name == name)
        .ok_or_else(|| ParseError::UnknownOption(written.to_owned()))?;
    let spec = match spec_text {
        None => None,
        Some(_) if !def.per_stream => return Err(ParseError::SpecifierNotAllowed(name.to_owned())),
        Some(text) => Some(StreamSpec::parse(text).map_err(ParseError::InvalidSpecifier)?),
    };
    Ok((def, spec))
}

/// Parses the arguments after the program name; options after the last file are an error (FFmpeg would only warn).
pub fn parse(program: Program, args: &[String]) -> Result<CommandLine, ParseError> {
    let command = parse_fragment(program, args)?;
    if !command.trailing.is_empty() {
        return Err(ParseError::TrailingOptions);
    }
    if program == Program::Ffprobe && command.inputs.len() != 1 {
        return Err(ParseError::InputCount(command.inputs.len()));
    }
    Ok(command)
}

/// Like [`parse`] for a piece of a command line: per-file options without a file are kept in `trailing`, and an
/// ffprobe line needs no input. Unknown options, missing values and bad specifiers are still errors.
pub fn parse_fragment(program: Program, args: &[String]) -> Result<CommandLine, ParseError> {
    let mut command = CommandLine {
        program,
        global: Vec::new(),
        inputs: Vec::new(),
        outputs: Vec::new(),
        trailing: Vec::new(),
    };
    let mut pending: Vec<Opt> = Vec::new();
    let mut n = 0;
    while n < args.len() {
        let arg = &args[n];
        n += 1;
        let is_url = arg == "-" || !arg.starts_with('-');
        if is_url {
            match program {
                Program::Ffmpeg => command.outputs.push(Output {
                    url: arg.clone(),
                    options: std::mem::take(&mut pending),
                }),
                Program::Ffprobe => command.inputs.push(Input {
                    url: arg.clone(),
                    options: Vec::new(),
                }),
            }
            continue;
        }
        let written = &arg[1..];
        if written == "i" {
            let url = args.get(n).ok_or_else(|| ParseError::MissingValue(arg.clone()))?;
            n += 1;
            command.inputs.push(Input {
                url: url.clone(),
                options: std::mem::take(&mut pending),
            });
            continue;
        }
        let (def, spec) = lookup(program, written)?;
        let value = if def.kind == Flag {
            OptValue::None
        } else {
            let text = args.get(n).ok_or_else(|| ParseError::MissingValue(arg.clone()))?;
            n += 1;
            match def.kind {
                Kind::Map => OptValue::Map(parse_map(text)?),
                Kind::Filter => OptValue::Filter(text.clone()),
                _ => OptValue::Text(text.clone()),
            }
        };
        let opt = Opt {
            name: def.name.to_owned(),
            spec,
            value,
        };
        if def.scope == Scope::Global {
            command.global.push(opt);
        } else {
            pending.push(opt);
        }
    }
    command.trailing = pending;
    Ok(command)
}

/// Parses a full argument list whose first element is the program name (`ffmpeg`, `ffprobe`, or a path ending in
/// them).
pub fn parse_with_program(args: &[String]) -> Result<CommandLine, ParseError> {
    let first = args.first().map(String::as_str).unwrap_or_default();
    let name = first.rsplit(['/', '\\']).next().unwrap_or_default();
    let program = match name {
        "ffmpeg" => Program::Ffmpeg,
        "ffprobe" => Program::Ffprobe,
        _ => return Err(ParseError::UnknownProgram),
    };
    parse(program, &args[1..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream_spec::StreamType;

    fn args(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    fn ffmpeg(text: &str) -> Result<CommandLine, ParseError> {
        parse(Program::Ffmpeg, &args(text))
    }

    #[test]
    fn parse_input_and_output_groups_keep_their_own_options() {
        let c = ffmpeg("-nostdin -ss 2 -i in.mkv -c:v copy -f null -").unwrap();
        assert_eq!(
            c.global,
            vec![Opt {
                name: "nostdin".into(),
                spec: None,
                value: OptValue::None
            }]
        );
        assert_eq!(c.inputs.len(), 1);
        assert_eq!(c.inputs[0].url, "in.mkv");
        assert_eq!(c.inputs[0].options[0].name, "ss");
        assert_eq!(c.outputs[0].url, "-");
        let names: Vec<_> = c.outputs[0].options.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, ["c", "f"]);
        assert_eq!(c.outputs[0].options[0].spec, Some(StreamSpec::Type(StreamType::Video)));
    }

    #[test]
    fn parse_global_option_after_the_output_stays_global() {
        let c = ffmpeg("-i a.mkv out.mkv -y").unwrap();
        assert_eq!(c.global[0].name, "y");
        assert!(c.outputs[0].options.is_empty());
    }

    #[test]
    fn parse_two_outputs_split_options_at_each_url() {
        let c = ffmpeg("-i a.mkv -c copy one.mkv -c:a aac two.mkv").unwrap();
        assert_eq!(c.outputs.len(), 2);
        assert_eq!(c.outputs[0].options.len(), 1);
        assert_eq!(c.outputs[1].options[0].spec, Some(StreamSpec::Type(StreamType::Audio)));
    }

    #[test]
    fn parse_unknown_option_is_an_error() {
        assert_eq!(
            ffmpeg("-i a.mkv -unknown_option 1 o.mkv"),
            Err(ParseError::UnknownOption("unknown_option".into()))
        );
    }

    #[test]
    fn parse_missing_value_is_an_error() {
        assert_eq!(ffmpeg("-i a.mkv -c"), Err(ParseError::MissingValue("-c".into())));
        assert_eq!(ffmpeg("-i"), Err(ParseError::MissingValue("-i".into())));
    }

    #[test]
    fn parse_options_without_a_file_are_trailing() {
        assert_eq!(ffmpeg("-i a.mkv o.mkv -c copy"), Err(ParseError::TrailingOptions));
        assert_eq!(ffmpeg("-codec:a:0 aac -b:a:0 128k"), Err(ParseError::TrailingOptions));
    }

    #[test]
    fn parse_specifier_on_an_option_without_one_is_an_error() {
        assert_eq!(
            ffmpeg("-i a.mkv -hls_time:v 6 o.m3u8"),
            Err(ParseError::SpecifierNotAllowed("hls_time".into()))
        );
    }

    #[test]
    fn parse_specifier_outside_subset_is_an_error() {
        assert!(matches!(
            ffmpeg("-i a.mkv -map 0:disp:default o.mkv"),
            Err(ParseError::InvalidMap(_))
        ));
        assert!(matches!(
            ffmpeg("-i a.mkv -c:g:0 copy o.mkv"),
            Err(ParseError::InvalidSpecifier(_))
        ));
    }

    #[test]
    fn parse_map_forms() {
        let m = |t| parse_map(t).unwrap();
        assert_eq!(
            m("0:v:0"),
            MapArg {
                negative: false,
                source: MapSource::Stream {
                    file: 0,
                    spec: Some(StreamSpec::TypeIndex(StreamType::Video, 0))
                },
                optional: false
            }
        );
        assert!(m("-0:s").negative);
        assert!(m("0:a:0?").optional);
        assert_eq!(
            m("0"),
            MapArg {
                negative: false,
                source: MapSource::Stream { file: 0, spec: None },
                optional: false
            }
        );
        assert_eq!(m("[v]").source, MapSource::Label("v".into()));
        assert_eq!(
            m("1:3").source,
            MapSource::Stream {
                file: 1,
                spec: Some(StreamSpec::Index(3))
            }
        );
    }

    #[test]
    fn parse_map_garbage_is_an_error() {
        for text in ["", "x", "0:v:0?x", "[v", "[]", ":v", "0:", "0:g:1"] {
            assert!(parse_map(text).is_err(), "{text:?} should be refused");
        }
    }

    #[test]
    fn parse_filter_graph_stays_text() {
        let c = ffmpeg("-i a.mkv -vf scale=640:360,format=yuv420p o.mp4").unwrap();
        assert_eq!(
            c.outputs[0].options[0].value,
            OptValue::Filter("scale=640:360,format=yuv420p".into())
        );
    }

    #[test]
    fn parse_value_may_start_with_a_dash() {
        let c = ffmpeg("-i a.mkv -map -0:s -c copy o.mkv").unwrap();
        assert!(matches!(&c.outputs[0].options[0].value, OptValue::Map(m) if m.negative));
    }

    #[test]
    fn parse_ffprobe_takes_one_input_and_keeps_all_options_global() {
        let c = parse(
            Program::Ffprobe,
            &args("-v warning -print_format json -show_streams -i in.mkv"),
        )
        .unwrap();
        assert_eq!(c.global.len(), 3);
        assert_eq!(c.inputs[0].url, "in.mkv");
        assert!(c.outputs.is_empty());
        assert_eq!(
            parse(Program::Ffprobe, &args("-show_format")),
            Err(ParseError::InputCount(0))
        );
        assert_eq!(
            parse(Program::Ffprobe, &args("-i a -i b")),
            Err(ParseError::InputCount(2))
        );
        assert!(parse(Program::Ffprobe, &args("-y -i a")).is_err());
    }

    #[test]
    fn parse_fragment_keeps_trailing_options() {
        let c = parse_fragment(Program::Ffmpeg, &args("-codec:a:0 aac -b:a:0 128k")).unwrap();
        assert_eq!(c.trailing.len(), 2);
        assert_eq!(
            parse_fragment(Program::Ffmpeg, &args("-c")),
            Err(ParseError::MissingValue("-c".into()))
        );
        assert!(parse_fragment(Program::Ffmpeg, &args("-bogus 1")).is_err());
    }

    #[test]
    fn parse_with_program_reads_the_program_name() {
        let c = parse_with_program(&args("/usr/bin/ffprobe -i a.mkv")).unwrap();
        assert_eq!(c.program, Program::Ffprobe);
        assert!(parse_with_program(&args("sme -i a.mkv")).is_err());
        assert!(parse_with_program(&[]).is_err());
    }
}
