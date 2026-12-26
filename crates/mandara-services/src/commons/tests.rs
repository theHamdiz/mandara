use std::collections::VecDeque;

use super::*;

/// A real answer, cut down to three photos.
const REPLY: &str = include_str!("reply.json");
/// Another, with titles in the languages Commons has them in.
const LANGUAGES: &str = include_str!("languages.json");
const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];
const THUMB: &str = "https://thumb.wikimedia.org/wikipedia/commons/thumb/a/ab/X.jpg/1920px-X.jpg";

/// Answers from a list and notes what was asked.
struct Fake {
    answers: VecDeque<Result<Reply, Failure>>,
    asked: Vec<String>,
    now: Instant,
    /// How long each answer takes.
    takes: Duration,
    /// Offline mode is switched on after this many requests.
    online: usize,
}

impl Transport for Fake {
    fn get(&mut self, url: &str, _: u64, _: &AtomicBool) -> Result<Reply, Failure> {
        self.asked.push(url.into());
        self.now += self.takes;
        self.answers.pop_front().expect("a request too many")
    }

    fn offline(&self) -> bool {
        self.asked.len() >= self.online
    }

    fn now(&self) -> Instant {
        self.now
    }
}

fn ok(body: &[u8]) -> Result<Reply, Failure> {
    Ok(Reply { status: 200, body: body.into(), ..Reply::default() })
}

fn to(location: &str) -> Result<Reply, Failure> {
    Ok(Reply { status: 302, location: Some(location.into()), ..Reply::default() })
}

fn commons(answers: impl IntoIterator<Item = Result<Reply, Failure>>) -> Commons<'static, Fake> {
    let net = Fake { answers: answers.into_iter().collect(), asked: Vec::new(), now: Instant::now(), takes: Duration::ZERO, online: usize::MAX };
    Commons { net, known: Box::leak(Box::new(Mutex::new(Known::new()))), line: Box::leak(Box::new(Line::new())) }
}

fn ask(c: &mut Commons<'_, Fake>) -> Result<Photo, Failure> {
    c.photo(Subject::Animals, 1600, 0, &AtomicBool::new(false))
}

/// [`REPLY`] with one photo, changed by `f`.
fn changed(f: impl Fn(&mut serde_json::Value)) -> Vec<u8> {
    let mut v: serde_json::Value = serde_json::from_str(REPLY).unwrap();
    let pages = v["query"]["pages"].as_array_mut().unwrap();
    pages.truncate(1);
    f(&mut pages[0]["imageinfo"][0]);
    serde_json::to_vec(&v).unwrap()
}

#[test]
fn a_real_answer_gives_photos_with_plain_credits() {
    let all = candidates(Subject::Animals, REPLY.as_bytes(), Lang::En).unwrap();
    assert_eq!(all.len(), 3);
    let cat = &all[0];
    assert_eq!((cat.title.as_str(), cat.author.as_str(), cat.licence.as_str()), ("Six weeks old cat (aka)", "André Karwath aka Aka", "CC BY-SA 2.5"));
    assert_eq!(cat.image.as_str(), "https://thumb.wikimedia.org/wikipedia/commons/thumb/c/c1/Six_weeks_old_cat_%28aka%29.jpg/1920px-Six_weeks_old_cat_%28aka%29.jpg", "without the tracking note");
    assert_eq!(cat.page, "https://commons.wikimedia.org/wiki/File:Six_weeks_old_cat_(aka).jpg");
    for c in &all {
        assert!(!c.author.contains(['<', '>', '&']) && is_free(&c.licence) && is_image(&c.image), "{c:?}");
    }
}

#[test]
fn a_handful_is_used_up_before_commons_is_asked_again() {
    let mut c = commons([ok(REPLY.as_bytes()), ok(JPEG), ok(JPEG), ok(JPEG), ok(REPLY.as_bytes()), ok(JPEG)]);
    let titles: Vec<String> = (0..3).map(|_| ask(&mut c).unwrap().credit.title).collect();
    assert!(titles[0] != titles[1] && titles[1] != titles[2]);
    let questions = |c: &Commons<'_, Fake>| c.net.asked.iter().filter(|u| u.contains("api.php")).count();
    assert_eq!((questions(&c), c.net.asked.len()), (1, 4));
    ask(&mut c).unwrap();
    assert_eq!(questions(&c), 2);
}

#[test]
fn the_question_names_the_subject_and_nothing_else() {
    for subject in Subject::ALL.into_iter().skip(1) {
        let mut named = std::collections::HashSet::new();
        for turn in 0..subject.categories().len() as u64 {
            let u = question(subject, 1600, turn << 8);
            assert!(is_api(&u) && secure(u.as_str()).is_some());
            let search = u.query_pairs().find(|(k, _)| k == "gsrsearch").unwrap().1.into_owned();
            let categories = search.strip_prefix("incategory:\"").and_then(|s| s.strip_suffix("\" filetype:bitmap")).unwrap();
            assert!(search.len() < 300, "Commons refuses longer searches: {search}");
            named.extend(categories.split('|').map(|c| c.strip_prefix("Featured pictures of ").unwrap().to_owned()));
        }
        assert_eq!(named.len(), subject.categories().len(), "every category gets its turn");
    }
    let keys: Vec<String> = question(Subject::Birds, 1600, 7).query_pairs().map(|(k, v)| if k == "gsrsearch" { k.into_owned() } else { format!("{k}={v}") }).collect();
    let all = [
        "action=query",
        "format=json",
        "formatversion=2",
        "generator=search",
        "gsrnamespace=6",
        "gsrsort=random",
        "gsrlimit=8",
        "gsrsearch",
        "prop=imageinfo",
        "iiprop=url|size|mime|extmetadata",
        "iiurlwidth=1600",
        "iiurlheight=1600",
        "iiextmetadatamultilang=1",
        "iiextmetadatafilter=LicenseShortName|Artist|ObjectName|ImageDescription",
    ];
    assert_eq!(keys, all);
}

/// What a server really gets: Mandara's name and version, and nothing about
/// whose it is.
#[test]
fn a_request_says_mandara_and_nothing_else() {
    use std::io::Write as _;
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/w/api.php?a=b", server.local_addr().unwrap());
    let request = std::thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let mut head = Vec::new();
        let mut byte = [0u8];
        while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap() == 1 {
            head.push(byte[0]);
        }
        stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nhi").unwrap();
        String::from_utf8(head).unwrap()
    });
    let reply = Https::new(false).get(&url, 10, &AtomicBool::new(false)).unwrap();
    assert_eq!((reply.status, reply.body.as_slice()), (200, b"hi".as_slice()));
    let request = request.join().unwrap();
    let mut lines = request.trim_end().lines();
    assert_eq!(lines.next(), Some("GET /w/api.php?a=b HTTP/1.1"));
    let mut headers: Vec<(String, &str)> = lines.map(|l| l.split_once(": ").unwrap()).map(|(k, v)| (k.to_lowercase(), v)).filter(|(k, _)| k != "host").collect();
    headers.sort();
    let agent = concat!("mandara-shell/", env!("CARGO_PKG_VERSION"), " (https://github.com/theHamdiz/mandara)");
    assert_eq!(headers, [("accept".to_owned(), "*/*"), ("user-agent".to_owned(), agent)]);
    assert!(matches!(Https::new(true).get(&url, 10, &AtomicBool::new(false)), Err(Failure::Unreachable(_))), "and only over HTTPS");
}

/// A server that takes its time, and how many it serves at once.
#[derive(Default)]
struct Slow {
    now: std::sync::atomic::AtomicUsize,
    most: std::sync::atomic::AtomicUsize,
    asked: std::sync::atomic::AtomicUsize,
    go_on: AtomicBool,
    offline: AtomicBool,
}

impl Transport for &Slow {
    fn get(&mut self, _: &str, _: u64, _: &AtomicBool) -> Result<Reply, Failure> {
        let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(now, Ordering::SeqCst);
        self.asked.fetch_add(1, Ordering::SeqCst);
        while !self.go_on.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        self.now.fetch_sub(1, Ordering::SeqCst);
        ok(REPLY.as_bytes())
    }

    fn offline(&self) -> bool {
        self.offline.load(Ordering::SeqCst)
    }
}

fn until(what: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !what() {
        assert!(Instant::now() < end, "nothing happened");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// A key held down: each photo calls off the one before it, and what still
/// connects can't be ended.
#[test]
fn a_held_key_has_one_request_running_and_one_waiting() {
    let (server, known, line) = (Slow::default(), Mutex::new(Known::new()), Line::new());
    let cancels: Vec<AtomicBool> = (0..12).map(|_| AtomicBool::new(false)).collect();
    std::thread::scope(|s| {
        let mut threads = Vec::new();
        for (i, cancel) in cancels.iter().enumerate() {
            if i > 0 {
                line.call_off(&cancels[i - 1]);
            }
            let (server, known, line) = (&server, &known, &line);
            threads.push(s.spawn(move || Commons { net: server, known, line }.photo(Subject::Birds, 1600, 0, cancel).map(|_| ())));
            match i {
                0 => until(|| server.now.load(Ordering::SeqCst) == 1),
                _ => until(|| line.state.lock().newest as usize == i + 1 || server.now.load(Ordering::SeqCst) == i + 1),
            }
        }
        // All but the first and the last went home without a request.
        until(|| threads.iter().filter(|t| !t.is_finished()).count() <= 2 || server.most.load(Ordering::SeqCst) > 1);
        server.go_on.store(true, Ordering::SeqCst);
        let ends: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(server.most.load(Ordering::SeqCst), 1, "at once");
        // The first one's answer, and the last one's question and picture.
        assert!(server.asked.load(Ordering::SeqCst) <= 3);
        assert!(ends[..11].iter().all(|e| *e == Err(Failure::Cancelled)), "{ends:?}");
        assert!(!matches!(ends[11], Err(Failure::Cancelled)));
    });
    assert!(!line.state.lock().running, "the next one goes at once");
}

/// The newest request waits, and one called off before its thread got to run
/// comes after it: the player still gets the photo.
#[test]
fn a_request_called_off_before_it_came_takes_nobodys_place() {
    let (line, live, gone) = (Line::new(), AtomicBool::new(false), AtomicBool::new(true));
    let running = line.turn(&live).unwrap();
    std::thread::scope(|s| {
        let waits = s.spawn(|| line.turn(&live).map(|_| ()));
        until(|| line.state.lock().newest == 2);
        assert_eq!(line.turn(&gone).map(|_| ()), Err(Failure::Cancelled));
        drop(running);
        assert_eq!(waits.join().unwrap(), Ok(()));
    });
}

/// The game is let go of while its photo is still being looked for.
#[test]
fn what_an_older_request_found_is_not_kept_after_letting_go() {
    let (server, known, line, cancel) = (Slow::default(), Mutex::new(Known::new()), Line::new(), AtomicBool::new(false));
    std::thread::scope(|s| {
        let photo = s.spawn(|| Commons { net: &server, known: &known, line: &line }.photo(Subject::Animals, 1600, 0, &cancel));
        until(|| server.now.load(Ordering::SeqCst) == 1);
        line.call_off(&cancel);
        known.lock().forget();
        server.go_on.store(true, Ordering::SeqCst);
        assert_eq!(photo.join().unwrap().unwrap_err(), Failure::Cancelled);
    });
    assert!(known.lock().left.is_empty());
}

#[test]
fn a_surprise_is_one_of_the_subjects_and_every_name_parses() {
    for seed in 0..40 {
        assert!(!Subject::Surprise.picked(seed).categories().is_empty());
    }
    let some: std::collections::HashSet<_> = (0..8).map(|s| Subject::Surprise.picked(s)).collect();
    assert_eq!(some.len(), 8, "each in turn");
    for s in Subject::ALL {
        assert_eq!((Subject::parse(s.id()), serde_json::to_value(s).unwrap()), (Some(s), s.id().into()));
        assert_eq!(s.picked(3) == s, s != Subject::Surprise);
    }
    assert_eq!((Subject::parse(" Birds "), Subject::parse("people")), (Some(Subject::Birds), None));
}

#[test]
fn photos_without_a_free_licence_or_an_author_are_passed_over() {
    let meta = |key: &'static str, value: &'static str| changed(move |i| i["extmetadata"][key]["value"] = value.into());
    assert_eq!(candidates(Subject::Animals, &meta("Artist", "Jane"), Lang::En).unwrap().len(), 1);
    for (key, value) in [("LicenseShortName", ""), ("LicenseShortName", "Fair use"), ("LicenseShortName", "CC BY-NC 2.0"), ("LicenseShortName", "CC BY-ND 4.0"), ("Artist", " "), ("Artist", "<script>x</script>"), ("Artist", "Unknown author")] {
        assert!(candidates(Subject::Animals, &meta(key, value), Lang::En).unwrap().is_empty(), "{key} {value}");
    }
    for key in ["LicenseShortName", "Artist"] {
        assert!(candidates(Subject::Animals, &changed(|i| drop(i["extmetadata"].as_object_mut().unwrap().remove(key))), Lang::En).unwrap().is_empty());
    }
    for free in ["CC0", "CC BY 4.0", "CC BY-SA 3.0 de", "CC-BY-SA-3.0", "Public domain", "FAL"] {
        assert!(is_free(free), "{free}");
    }
}

#[test]
fn a_strangers_text_is_one_plain_line() {
    let c = |html: &'static str| candidates(Subject::Animals, &changed(|i| i["extmetadata"]["Artist"]["value"] = html.into()), Lang::En).unwrap().remove(0).author;
    assert_eq!(c("<a href='javascript:x()' onclick=y>Ann &amp; Bo</a>\n<script>alert(1)</script>"), "Ann & Bo");
    assert_eq!(c("A\u{202e}nn\u{2066}\u{7}"), "Ann");
    assert_eq!(c("علی\u{200c}رضا"), "علی\u{200c}رضا", "a joiner is part of a name's spelling");
    assert!(c(Box::leak("<b>é".repeat(9_000).into_boxed_str())).chars().count() <= MAX_AUTHOR + 1);
    let untitled = candidates(Subject::Animals, &changed(|i| drop(i["extmetadata"].as_object_mut().unwrap().remove("ObjectName"))), Lang::En).unwrap();
    assert_eq!(untitled[0].title, "Six weeks old cat (aka)", "its file's name");
}

#[test]
fn a_title_is_one_people_wrote_in_a_language_the_reader_knows() {
    let all = |lang| candidates(Subject::Buildings, LANGUAGES.as_bytes(), lang).unwrap();
    let titles = |lang| all(lang).into_iter().map(|c| c.title).collect::<Vec<_>>();
    // Written in German only: no title for an English reader, so its file's
    // name. A long description is none either.
    assert_eq!(titles(Lang::En), ["Shasta Dam under construction, California", "2020-04-21-Mediapark Drone", "Театр на Подолі", "Eastern wood pewee in Central Park"]);
    assert_eq!(titles(Lang::De)[1], "Mediapark mit KölnTurm");
    assert_eq!(titles(Lang::Fr)[0], "Construction du barrage de Shasta, en Californie, en juin 1942");
    assert_eq!(titles(Lang::Ar), titles(Lang::En), "English where there is no Arabic");
    let credits = |lang| all(lang).into_iter().map(|c| (c.author, c.licence)).collect::<Vec<_>>();
    assert_eq!(credits(Lang::Ar), credits(Lang::En), "a name and a licence stay as they are");
}

#[test]
fn a_title_comes_before_a_description_and_the_readers_language_before_english() {
    use serde_json::json;
    let named = |name: serde_json::Value, description: serde_json::Value, lang| {
        let meta = Meta { name: Some(Value { value: name }), description: Some(Value { value: description }), ..Meta::default() };
        title(Subject::Birds, "File:Empidonax-flavescens-001.jpg", &meta, lang)
    };
    let both = |lang| named(json!({ "en": "A bird", "ar": "طائر", "_type": "lang" }), json!({ "en": "Seen in May.", "fr": "Vu en mai.", "pt-br": "Visto em maio", "_type": "lang" }), lang);
    assert_eq!([Lang::En, Lang::Ar, Lang::Fr, Lang::Pt, Lang::Ja].map(both), ["A bird", "طائر", "Vu en mai", "Visto em maio", "A bird"]);
    let described = |text: serde_json::Value| named("Empidonax-flavescens-001".into(), text, Lang::En);
    let file = "Empidonax flavescens";
    assert_eq!(described(json!({ "en": "word ".repeat(40) })), file, "too long");
    assert_eq!(described(json!({ "en": format!("<a href='{}'>x</a> A bird", "y".repeat(MAX_MARKUP)) })), file, "too much markup");
    assert_eq!(described("In a language nobody names".into()), file);
    assert_eq!(described(json!({ "_type": "lang" })), file);
    assert_eq!(described(json!({ "en": "Washington D.C." })), "Washington D.C.", "its own full stops");
    assert_eq!(named("Yellowish flycatcher".into(), "x".into(), Lang::En), "Yellowish flycatcher");
    assert_eq!(named(7.into(), 7.into(), Lang::En), file);
}

#[test]
fn a_files_name_becomes_words() {
    for (file, title) in [
        ("File:Empidonax-flavescens-001.jpg", "Empidonax flavescens"),
        ("File:Six_weeks_old_cat_(aka).jpg", "Six weeks old cat (aka)"),
        ("File:Eastern wood pewee (71095).jpg", "Eastern wood pewee"),
        ("File:Cervus elaphus Luc Viatour 2.jpg", "Cervus elaphus Luc Viatour"),
        ("File:Pont Saint-Bénézet, 3 (12).jpg", "Pont Saint-Bénézet"),
        ("File:Molecule of CO2.png", "Molecule of CO2"),
        ("File:DSC_0123.JPG", "DSC 0123"),
        ("File:20230415-123456.jpg", "20230415 123456"),
        ("File:قلعة_قايتباي_02.jpg", "قلعة قايتباي"),
        ("File:(7).jpg", "(7)"),
    ] {
        assert_eq!(file_title(file, false), title, "{file}");
    }
    // Where a number may be the name itself, only a counter goes.
    for (file, title) in [("File:NGC 4414.jpg", "NGC 4414"), ("File:Boeing 747 (3).jpg", "Boeing 747"), ("File:Apollo 11 02.jpg", "Apollo 11"), ("File:Boeing 747-004.jpg", "Boeing 747")] {
        assert_eq!(file_title(file, true), title, "{file}");
    }
}

#[test]
fn only_wikimedias_own_secure_addresses_are_used() {
    for url in [
        "http://upload.wikimedia.org/wikipedia/commons/a.jpg",
        "https://upload.wikimedia.org.evil.example/wikipedia/commons/a.jpg",
        "https://evil.example/wikipedia/commons/a.jpg",
        "https://upload.wikimedia.org@evil.example/wikipedia/commons/a.jpg",
        "https://me:pw@upload.wikimedia.org/wikipedia/commons/a.jpg",
        "https://upload.wikimedia.org:8443/wikipedia/commons/a.jpg",
        "https://upload.wikimedia.org/wikipedia/en/a.jpg",
        "https://127.0.0.1/wikipedia/commons/a.jpg",
        "file:///etc/passwd",
        "",
    ] {
        assert!(candidates(Subject::Animals, &changed(|i| i["thumburl"] = url.into()), Lang::En).unwrap().is_empty(), "{url}");
    }
    for url in ["https://evil.example/wiki/File:A.jpg", "http://commons.wikimedia.org/wiki/File:A.jpg", "https://commons.wikimedia.org/w/index.php?title=File:A.jpg", "javascript:alert(1)"] {
        assert!(candidates(Subject::Animals, &changed(|i| i["descriptionurl"] = url.into()), Lang::En).unwrap().is_empty(), "{url}");
        let credit = Credit { subject: Subject::Food, title: String::new(), author: String::new(), licence: String::new(), page: url.into() };
        assert_eq!(credit.link(), None, "nor from a save: {url}");
    }
}

#[test]
fn redirects_stay_on_wikimedias_hosts_and_end() {
    let mut c = commons([ok(REPLY.as_bytes()), to(THUMB), ok(JPEG)]);
    assert_eq!(ask(&mut c).unwrap().bytes, JPEG);
    assert_eq!(c.net.asked[2], THUMB);
    for bad in ["https://evil.example/a.jpg", "http://thumb.wikimedia.org/wikipedia/commons/a.jpg", "//evil.example/wikipedia/commons/a.jpg", "https://commons.wikimedia.org/wiki/File:A.jpg"] {
        let mut c = commons([ok(REPLY.as_bytes()), to(bad)]);
        assert!(matches!(ask(&mut c), Err(Failure::Unusable(_))), "{bad}");
        assert_eq!(c.net.asked.len(), 2, "{bad} is never asked");
    }
    let mut c = commons(std::iter::once(ok(REPLY.as_bytes())).chain((0..=MAX_REDIRECTS).map(|_| to(THUMB))));
    assert!(matches!(ask(&mut c), Err(Failure::Unusable(_))));
}

#[test]
fn small_long_or_foreign_pictures_are_passed_over() {
    for (key, value) in [("mime", "image/svg+xml".into()), ("mime", "image/tiff".into()), ("mime", "image/gif".into()), ("height", 300.into()), ("height", 900.into())] {
        let value: serde_json::Value = value;
        assert!(candidates(Subject::Animals, &changed(|i| i[key] = value.clone()), Lang::En).unwrap().is_empty(), "{key} {value}");
    }
}

#[test]
fn answers_that_are_no_photo_end_without_another_try() {
    for (answers, asked) in [
        (vec![ok(b"<html>busy</html>")], 1),
        (vec![ok(br#"{"batchcomplete":true}"#)], 1),
        (vec![Ok(Reply { status: 500, ..Reply::default() })], 1),
        (vec![ok(REPLY.as_bytes()), ok(b"<html>not a photo</html>")], 2),
        (vec![ok(REPLY.as_bytes()), ok(b"GIF89a")], 2),
        (vec![ok(REPLY.as_bytes()), Ok(Reply { status: 404, ..Reply::default() })], 2),
    ] {
        let mut c = commons(answers);
        assert!(matches!(ask(&mut c), Err(Failure::Unusable(_))));
        assert_eq!(c.net.asked.len(), asked);
    }
    let mut c = commons([Err(Failure::Unreachable("no route".into()))]);
    assert_eq!(ask(&mut c).unwrap_err(), Failure::Unreachable("no route".into()));
}

#[test]
fn a_busy_server_gets_the_quiet_it_asked_for() {
    let busy = |after: Option<&str>| Ok(Reply { status: 429, retry_after: after.map(Into::into), ..Reply::default() });
    let never = AtomicBool::new(false);
    for (after, quiet) in [(Some("120"), Duration::from_secs(120)), (None, QUIET), (Some("Thu, 24 Dec 2026 10:00:00 GMT"), QUIET), (Some("99999999"), MAX_QUIET)] {
        let mut c = commons([busy(after), ok(REPLY.as_bytes()), ok(JPEG)]);
        // The answer came long after the request was made.
        c.net.takes = Duration::from_secs(20);
        assert_eq!(c.photo(Subject::Animals, 1600, 0, &never).map(|_| ()), Err(Failure::Busy));
        let t = c.net.now;
        let mut at = |now| {
            c.net.now = now;
            c.photo(Subject::Animals, 1600, 0, &never).map(|_| ())
        };
        assert_eq!(at(t + quiet - Duration::from_secs(1)), Err(Failure::Busy), "without asking");
        assert_eq!(at(t + quiet), Ok(()));
        assert_eq!(c.net.asked.len(), 3);
    }
}

/// Offline mode switched on at any step: what runs may end, nothing new is
/// asked.
#[test]
fn offline_mode_ends_the_requests_wherever_they_are() {
    let answers = || [ok(REPLY.as_bytes()), to(THUMB), to(THUMB), ok(JPEG)];
    for asked in 0..answers().len() {
        let mut c = commons(answers());
        c.net.online = asked;
        assert_eq!(ask(&mut c).unwrap_err(), Failure::Offline, "after {asked} requests");
        assert_eq!(c.net.asked.len(), asked);
    }
    let mut c = commons(answers());
    c.net.online = answers().len();
    assert_eq!(ask(&mut c).unwrap().bytes, JPEG, "it was all there");
}

/// One waits for the request before it to end, and offline mode is switched
/// on meanwhile.
#[test]
fn a_photo_that_waited_for_its_turn_asks_nothing_offline() {
    let (server, known, line, cancel) = (Slow::default(), Mutex::new(Known::new()), Line::new(), AtomicBool::new(false));
    let running = line.turn(&cancel).unwrap();
    std::thread::scope(|s| {
        let waits = s.spawn(|| Commons { net: &server, known: &known, line: &line }.photo(Subject::Animals, 1600, 0, &cancel).map(|_| ()));
        until(|| line.state.lock().newest == 2);
        server.offline.store(true, Ordering::SeqCst);
        // So that the test ends if it does ask.
        server.go_on.store(true, Ordering::SeqCst);
        drop(running);
        assert_eq!(waits.join().unwrap(), Err(Failure::Offline));
    });
    assert_eq!(server.asked.load(Ordering::SeqCst), 0);
}

#[test]
fn cancelled_asks_nothing_more() {
    let mut c = commons([]);
    assert_eq!(c.photo(Subject::Animals, 1600, 0, &AtomicBool::new(true)).unwrap_err(), Failure::Cancelled);
    assert!(c.net.asked.is_empty());
}
