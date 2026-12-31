//! Which audio track and which subtitles a film starts with, and what the next episode takes over.
//!
//! The server decides first: it knows the user's languages and subtitle mode, and what they chose
//! the last time they played this very film. mpv's own rules know none of that. It keeps a choice
//! for each episode by itself, though, so what was changed while watching holds for the other
//! episodes of the show here, until OmniDeck ends. The picture options (F2 to F6) do too.
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// An audio or subtitle track, as the server lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    audio: bool,
    /// The server's number.
    index: u64,
    /// mpv's number: it counts the tracks in the file, audio and subtitles apart, from 1.
    /// None for a file beside the film.
    id: Option<u64>,
    lang: String,
    title: String,
    codec: String,
    forced: bool,
    /// Subtitles beside the film: where, below the server's address. The stream does not contain
    /// them, so mpv has to be told.
    file: Option<String>,
}

/// What was changed in an episode. `subs`: None inside is "off".
#[derive(Clone, Default)]
struct Kept {
    audio: Option<Track>,
    subs: Option<Option<Track>>,
    picture: Vec<String>,
}

/// By show. Never more than somebody watches between two starts of OmniDeck.
static KEPT: Mutex<BTreeMap<String, Kept>> = Mutex::new(BTreeMap::new());

fn kept() -> std::sync::MutexGuard<'static, BTreeMap<String, Kept>> {
    KEPT.lock().unwrap_or_else(|e| e.into_inner())
}

/// The server's "no subtitles".
const OFF: i64 = -1;

#[derive(Debug, Default, PartialEq)]
pub struct Film {
    show: Option<String>,
    tracks: Vec<Track>,
    /// The server's numbers. None: it does not say, so mpv chooses.
    audio: Option<i64>,
    subs: Option<i64>,
    picture: Vec<String>,
    /// For the playback reports. The server remembers what it is told for this film, so it is told
    /// only what somebody chose: its own choice would no longer follow the user's settings.
    pub told_audio: Option<i64>,
    pub told_subs: Option<i64>,
}

impl Film {
    /// From the film's full item.
    pub fn new(id: &str, item: &Value) -> Film {
        let show = item["SeriesId"].as_str().filter(|_| item["Type"] == "Episode").map(str::to_string);
        // Without a choice the server streams the version with the item's own id, else the first one.
        let versions = item["MediaSources"].as_array().map(Vec::as_slice).unwrap_or_default();
        let src = versions.iter().find(|s| s["Id"] == id).or(versions.first()).unwrap_or(&Value::Null);
        let streams = src["MediaStreams"].as_array().map(Vec::as_slice).unwrap_or_default();
        let mut film = Film { show, tracks: tracks(id, src["Id"].as_str(), streams), ..Film::default() };
        if !streams.is_empty() {
            film.audio = src["DefaultAudioStreamIndex"].as_i64();
            film.subs = Some(src["DefaultSubtitleStreamIndex"].as_i64().unwrap_or(OFF));
        }
        let kept = film.show.as_ref().and_then(|s| kept().get(s).cloned()).unwrap_or_default();
        if let Some(t) = kept.audio.and_then(|t| film.like(&t)) {
            (film.audio, film.told_audio) = (Some(t), Some(t));
        }
        let subs = match kept.subs {
            Some(Some(t)) => film.like(&t),
            Some(None) => Some(OFF),
            None => None,
        };
        if subs.is_some() {
            (film.subs, film.told_subs) = (subs, subs);
        }
        film.picture = kept.picture;
        film
    }

    /// The track of this episode that is the same as `t` was in another one: the language has to
    /// be, and full subtitles are never replaced by the ones for foreign words only.
    fn like(&self, t: &Track) -> Option<i64> {
        let same = |o: &&Track| o.audio == t.audio && o.lang == t.lang && (t.audio || o.forced == t.forced);
        let close = |o: &&Track| (o.title == t.title, o.codec == t.codec, o.id == t.id);
        self.tracks.iter().rev().filter(same).max_by_key(close).map(|o| o.index as i64)
    }

    fn track(&self, audio: bool, index: Option<i64>) -> Option<&Track> {
        self.tracks.iter().find(|t| t.audio == audio && Some(t.index as i64) == index)
    }

    /// mpv's `aid` and `sid`, where they are known. A file beside the film comes later
    /// ([`Self::commands`]); until then there are no subtitles.
    fn ids(&self) -> [(&'static str, Option<String>); 2] {
        let id = |t: &Track| t.id.map(|i| i.to_string());
        let sid = match self.track(false, self.subs) {
            Some(t) => Some(id(t).unwrap_or("no".into())),
            None => (self.subs == Some(OFF)).then(|| "no".into()),
        };
        [("aid", self.track(true, self.audio).and_then(id)), ("sid", sid)]
    }

    /// For mpv's command line. A track that is not there after all is the same as none given.
    pub fn flags(&self) -> Vec<String> {
        let ids = self.ids().into_iter().filter_map(|(k, v)| Some(format!("--{k}={}", v?)));
        ids.chain(self.picture.iter().map(|p| format!("--script-opts-append=omnideck-{p}"))).collect()
    }

    /// For mpv's socket once the film runs, one per line: the subtitle files, and then the
    /// question what is playing. In this order, so that the first answer is where it started and
    /// any later one is a change. `late`: mpv started without [`Self::flags`].
    ///
    /// Not on the command line, where mpv would switch the first file on for everybody and call it
    /// "Stream.srt".
    pub fn commands(&self, base: &str, late: bool) -> String {
        let ids = self.ids().into_iter().filter(|_| late).filter_map(|(k, v)| Some(json!(["set_property", k, v?])));
        let files = self.tracks.iter().filter_map(|t| {
            let how = if Some(t.index as i64) == self.subs { "select" } else { "auto" };
            Some(json!(["sub-add", format!("{base}{}", t.file.as_ref()?), how, t.title, t.lang]))
        });
        let ask = [(4, "current-tracks/audio"), (5, "current-tracks/sub"), (6, "user-data/omnideck-toggles")];
        let ask = ask.into_iter().map(|(n, p)| json!(["observe_property", n, p]));
        ids.chain(files).chain(ask).map(|c| format!("{}\n", json!({ "command": c }))).collect()
    }

    /// Somebody chose another track while watching. `now` is mpv's answer, null for none. True if
    /// the server should hear of it.
    pub fn changed(&mut self, audio: bool, now: &Value) -> bool {
        let is = |t: &&Track| {
            t.audio == audio
                && match (&t.file, now["external"] == true) {
                    (Some(f), true) => now["external-filename"].as_str().is_some_and(|n| n.ends_with(f.as_str())),
                    (None, false) => t.id.is_some() && t.id == now["id"].as_u64(),
                    _ => false,
                }
        };
        let track = self.tracks.iter().find(is).cloned();
        // Sound switched off is not a language, and a track of the user's own means nothing elsewhere.
        if track.is_none() && (audio || !now.is_null()) {
            return false;
        }
        let index = Some(track.as_ref().map_or(OFF, |t| t.index as i64));
        if audio { self.told_audio = index } else { self.told_subs = index }
        self.keep(|k| if audio { k.audio = track } else { k.subs = Some(track) });
        true
    }

    /// The picture options as omnideck-toggles.lua has them now.
    pub fn picture(&self, now: &Value) {
        let word = |v: &Value| match v {
            Value::Bool(b) => Some(if *b { "yes" } else { "no" }.to_string()),
            Value::String(s) if s.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ') => Some(s.clone()),
            _ => None,
        };
        let on = ["interp", "denoise", "stretch", "upscale", "deband"];
        let picture = on.iter().filter_map(|k| Some(format!("{k}={}", word(&now[*k])?))).collect();
        self.keep(|k| k.picture = picture);
    }

    fn keep(&self, change: impl FnOnce(&mut Kept)) {
        if let Some(show) = &self.show {
            change(kept().entry(show.clone()).or_default());
        }
    }
}

/// `src`: the id of the version that plays. Subtitle files are text only: the picture formats
/// (`.sup`, `.sub`) are not served as files.
fn tracks(id: &str, src: Option<&str>, streams: &[Value]) -> Vec<Track> {
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    let mut count = [0; 2];
    let track = |m: &Value| {
        let audio = match m["Type"].as_str()? {
            "Audio" => true,
            "Subtitle" => false,
            _ => return None,
        };
        let index = m["Index"].as_u64()?;
        let codec = text(&m["Codec"]).to_ascii_lowercase();
        let mut file = None;
        let id = if m["IsExternal"] == true {
            let format = match codec.as_str() {
                "subrip" | "srt" if !audio => "srt",
                "ass" if !audio => "ass",
                "ssa" if !audio => "ssa",
                "webvtt" | "vtt" if !audio => "vtt",
                _ => return None,
            };
            let src = src.filter(|s| crate::media_server::valid_id(s))?;
            file = Some(format!("/Videos/{id}/{src}/Subtitles/{index}/0/Stream.{format}"));
            None
        } else {
            count[usize::from(audio)] += 1;
            Some(count[usize::from(audio)])
        };
        let title = Some(text(&m["Title"])).filter(|t| !t.is_empty()).unwrap_or_else(|| text(&m["DisplayTitle"]));
        Some(Track { audio, index, id, lang: text(&m["Language"]), title, codec, forced: m["IsForced"] == true, file })
    };
    streams.iter().filter_map(track).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(kind: &str, index: u64, lang: &str, title: &str) -> Value {
        json!({ "Type": kind, "Index": index, "Codec": if kind == "Audio" { "aac" } else { "subrip" },
                "Language": lang, "Title": title, "IsExternal": false, "IsForced": title == "Signs" })
    }
    fn beside(index: u64, codec: &str, lang: &str) -> Value {
        json!({ "Type": "Subtitle", "Index": index, "Codec": codec, "Language": lang, "IsExternal": true, "DisplayTitle": "beside" })
    }
    fn episode(id: &str, show: &str, audio: u64, subs: Option<u64>, streams: &[Value]) -> Value {
        let mut src = json!({ "Id": id, "DefaultAudioStreamIndex": audio, "MediaStreams": streams });
        if let Some(s) = subs { src["DefaultSubtitleStreamIndex"] = json!(s) }
        json!({ "Id": id, "Type": "Episode", "SeriesId": show, "MediaSources": [src] })
    }
    /// Japanese and English sound; signs, full English and a German file.
    fn streams() -> Vec<Value> {
        vec![
            stream("Video", 0, "", ""), stream("Audio", 1, "jpn", ""), stream("Audio", 2, "eng", "Dub"),
            stream("Subtitle", 3, "eng", "Signs"), stream("Subtitle", 4, "eng", "Full"), beside(5, "srt", "ger"),
        ]
    }

    #[test]
    fn the_servers_choice_comes_in_mpvs_numbers() {
        let flags = |audio, subs| Film::new("e1", &episode("e1", "numbers", audio, subs, &streams())).flags();
        assert_eq!(flags(1, Some(4)), ["--aid=1", "--sid=2"]);
        assert_eq!(flags(2, None), ["--aid=2", "--sid=no"]);
        assert_eq!(flags(2, Some(5)), ["--aid=2", "--sid=no"], "a file beside the film comes later");
        assert_eq!(flags(9, Some(9)), [""; 0], "numbers that fit nothing leave it to mpv");
        // The server knows nothing about the film: mpv chooses.
        for odd in [json!({}), json!({ "MediaSources": [] }), json!({ "MediaSources": [{ "Id": "e1", "MediaStreams": [] }] })] {
            assert_eq!(Film::new("e1", &odd), Film::default());
        }
    }

    #[test]
    fn mpv_gets_the_files_first_and_the_questions_last() {
        let lines = |f: &Film, late| -> Vec<Value> {
            f.commands("http://jf", late).lines().map(|l| serde_json::from_str::<Value>(l).unwrap()["command"].clone()).collect()
        };
        let film = Film::new("e1", &episode("e1", "files", 1, Some(5), &streams()));
        let sent = lines(&film, false);
        assert_eq!(sent[0], json!(["sub-add", "http://jf/Videos/e1/e1/Subtitles/5/0/Stream.srt", "select", "beside", "ger"]));
        assert_eq!(sent.len(), 4);
        assert!(sent[1..].iter().all(|c| c[0] == "observe_property"), "{sent:?}");
        let sent = lines(&film, true);
        assert_eq!(sent[..2], [json!(["set_property", "aid", "1"]), json!(["set_property", "sid", "no"])]);
        let off = Film::new("e1", &episode("e1", "files", 1, None, &streams()));
        assert_eq!(lines(&off, false)[0][2], "auto");
    }

    #[test]
    fn subtitle_files_are_text_and_only_of_the_version_that_plays() {
        let files = |id: &str, item: &Value| -> Vec<String> { Film::new(id, item).tracks.into_iter().filter_map(|t| t.file).collect() };
        let two = |a: &str| json!({ "MediaSources": [
            { "Id": a, "MediaStreams": [beside(9, "subrip", "")] },
            { "Id": "f1", "MediaStreams": [beside(3, "SubRip", ""), beside(4, "ass", ""), beside(5, "PGSSUB", ""), beside(6, "webvtt", "")] },
        ] });
        assert_eq!(files("f1", &two("f1-4k")), ["3/0/Stream.srt", "4/0/Stream.ass", "6/0/Stream.vtt"].map(|n| format!("/Videos/f1/f1/Subtitles/{n}")));
        assert_eq!(files("other", &two("f1-4k")), ["/Videos/other/f1-4k/Subtitles/9/0/Stream.srt"]);
        assert_eq!(files("other", &two("a/../b")), [""; 0]);
    }

    #[test]
    fn a_change_holds_for_the_show_and_nothing_else() {
        let next = |show: &str, streams: &[Value]| Film::new("e2", &episode("e2", show, 1, Some(4), streams));
        let mut one = Film::new("e1", &episode("e1", "hold", 1, Some(4), &streams()));
        assert_eq!((one.told_audio, one.told_subs), (None, None), "its own choice is not news to the server");
        assert!(one.changed(true, &json!({ "id": 2, "external": false })));
        assert!(one.changed(false, &Value::Null));
        assert_eq!((one.told_audio, one.told_subs), (Some(2), Some(OFF)));

        let two = next("hold", &streams());
        assert_eq!(two.flags(), ["--aid=2", "--sid=no"]);
        assert_eq!((two.told_audio, two.told_subs), (Some(2), Some(OFF)));
        assert_eq!(next("another show", &streams()).flags(), ["--aid=1", "--sid=2"]);
        // Other numbers and one more track: found by language and title.
        let mut other = streams();
        other.insert(1, stream("Audio", 7, "eng", "Commentary"));
        assert_eq!(next("hold", &other).flags()[0], "--aid=3");
        // No English sound in this one: the server's choice, and the one after it has it again.
        assert_eq!(next("hold", &[stream("Audio", 1, "jpn", "")]).flags(), ["--aid=1", "--sid=no"]);
        assert_eq!(next("hold", &streams()).flags()[0], "--aid=2");
    }

    #[test]
    fn subtitles_are_found_again() {
        let mut one = Film::new("e1", &episode("e1", "again", 1, None, &streams()));
        assert!(one.changed(false, &json!({ "id": 2, "external": false })));
        let signs = [stream("Audio", 1, "jpn", ""), stream("Subtitle", 3, "eng", "Signs")];
        assert_eq!(Film::new("e2", &episode("e2", "again", 1, None, &signs)).flags(), ["--aid=1", "--sid=no"], "signs are not a replacement");
        let url = "http://jf/Videos/e1/e1/Subtitles/5/0/Stream.srt";
        assert!(one.changed(false, &json!({ "id": 3, "external": true, "external-filename": url })));
        let two = Film::new("e2", &episode("e2", "again", 1, None, &streams()));
        assert!(two.commands("", false).contains(r#""/Videos/e2/e2/Subtitles/5/0/Stream.srt","select""#));
        // Neither the sound switched off nor a file from elsewhere is a choice for the next one.
        assert!(!one.changed(true, &Value::Null));
        assert!(!one.changed(false, &json!({ "id": 4, "external": true, "external-filename": "/home/u/own.srt" })));
        assert_eq!(one.told_subs, Some(5));
    }

    #[test]
    fn the_picture_options_go_along() {
        let film = |show: &str| Film::new("e1", &episode("e1", show, 1, None, &[]));
        film("picture").picture(&json!({ "interp": "smooth", "denoise": true, "stretch": false, "upscale": "FSRCNNX 16", "deband": 1, "target": 60 }));
        assert_eq!(film("picture").flags(), ["interp=smooth", "denoise=yes", "stretch=no", "upscale=FSRCNNX 16"].map(|o| format!("--script-opts-append=omnideck-{o}")));
        film("picture").picture(&json!({ "interp": "off,x=1" }));
        assert_eq!(film("picture").flags(), [""; 0]);
        // A film is no episode.
        let alone = Film::new("f", &json!({ "Type": "Movie" }));
        alone.picture(&json!({ "interp": "smooth" }));
        assert_eq!(Film::new("f", &json!({ "Type": "Movie" })).flags(), [""; 0]);
    }
}
