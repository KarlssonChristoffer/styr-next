use super::*;

#[test]
fn every_download_is_exact_and_over_https() {
    let programs = PROGRAM.map(|p| p.archive);
    for d in MODELS.iter().map(|(_, d)| *d).chain([DETECTOR]).chain(programs) {
        assert!(
            d.url.starts_with("https://huggingface.co/")
                || d.url.starts_with("https://github.com/ggml-org/whisper.cpp/releases/download/v")
        );
        assert!(!d.url.contains("/main/") && !d.url.contains("/latest/"), "{} can change", d.url);
        assert!(d.size > 0 && d.sum.len() == 64);
    }
    assert!(MODELS.iter().any(|(name, _)| *name == MODEL));
    assert!(CURL.windows(2).any(|w| w == ["--proto", "=https"]) && CURL.windows(2).any(|w| w == ["--proto-redir", "=https"]));
}

#[test]
fn a_short_phrase_is_a_short_look() {
    assert_eq!(window(RATE * 2), 256);
    assert_eq!(window(11 * RATE * 2), 640);
    assert_eq!(window(MOST), 1500);
}

#[test]
fn the_sound_is_a_wav_file() {
    let h = header(4);
    assert_eq!(h.len(), 44);
    assert_eq!((&h[..4], &h[8..16], &h[36..40]), (&b"RIFF"[..], &b"WAVEfmt "[..], &b"data"[..]));
    assert_eq!((h[4], h[40]), (40, 4));
}

/// A download made here, with stand-ins for curl and the program. Shell scripts, so not on Windows.
#[cfg(unix)]
mod unix {
    use super::*;
    use std::process::Command;
    use tempfile::TempDir;

    /// Written by another process: a script that this one still has open somewhere cannot be started.
    fn script(path: &Path, text: &str) {
        let draft = path.with_extension("draft");
        std::fs::write(&draft, format!("#!/bin/sh\n{text}\n")).unwrap();
        let copy = "cp \"$1\" \"$2\" && chmod 755 \"$2\" && rm \"$1\"";
        assert!(Command::new("sh").args(["-c", copy, "sh"]).arg(&draft).arg(path).status().unwrap().success());
    }

    const HEARS: &str = r#"case "$*" in *--version*) exit 0;; esac
cat > /dev/null; printf '\n  Byt namn\n på knappen \n'"#;

    struct World {
        dir: TempDir,
        it: Arc<Dictation>,
    }
    impl World {
        fn site(&self, file: &str) -> PathBuf {
            self.dir.path().join("site").join(file)
        }
        async fn settled(&self) -> Value {
            for _ in 0..400 {
                let state = self.it.state().await;
                if state["state"] != "fetching" {
                    return state;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("the download never ended");
        }
        async fn fetched(&self) -> Value {
            self.it.install().unwrap();
            self.settled().await
        }
        /// What is on the disk, apart from what the site has.
        fn kept(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&self.it.dir)
                .map(|d| d.map(|f| f.unwrap().file_name().into_string().unwrap()).collect())
                .unwrap_or_default();
            names.sort();
            names
        }
    }

    fn world(program: &str) -> World {
        let dir = tempfile::tempdir().unwrap();
        let site = dir.path().join("site");
        let inside = site.join("bin");
        std::fs::create_dir_all(&inside).unwrap();
        script(&inside.join(NAME), program);
        std::fs::write(inside.join("libggml.so"), "library").unwrap();
        let kept = folder_sum(&inside).unwrap();
        std::fs::write(inside.join("whisper-server"), "not needed").unwrap();
        let archive = site.join("program");
        assert!(Command::new("tar").arg("-czf").arg(&archive).arg("-C").arg(&site).arg("bin").status().unwrap().success());
        std::fs::write(site.join("model"), "a model").unwrap();
        std::fs::write(site.join("detector"), "a detector").unwrap();
        let curl = dir.path().join("curl");
        // Writes where it is told, as curl does, and notes what it was asked for.
        let log = dir.path().join("asked").display().to_string();
        script(
            &curl,
            &format!(
                r#"for a; do [ "$was" = --output ] && to=$a; was=$a; done
echo "$was" >> '{log}'
[ -e '{site}/slow' ] && echo part > "$to" && exec sleep 30
cat '{site}/'"${{was##*/}}" > "$to"
[ -e '{site}/cut' ] && echo 'connection lost' >&2 && exit 18
exit 0"#,
                site = site.display()
            ),
        );
        let download = |name: &str| Download {
            url: String::leak(format!("https://example.test/{name}")),
            size: std::fs::metadata(site.join(name)).unwrap().len(),
            sum: String::leak(file_sum(&site.join(name)).unwrap()),
        };
        let it = Arc::new(Dictation {
            dir: dir.path().join("home/dictation"),
            own: None,
            program: Some(Program { archive: download("program"), inside: "bin", sum: String::leak(kept) }),
            name: "small",
            model: download("model"),
            detector: download("detector"),
            curl,
            tar: "tar".into(),
            files: Default::default(),
            now: Default::default(),
        });
        World { dir, it }
    }
    fn sound() -> axum::body::Bytes {
        vec![0; 3200].into()
    }

    #[tokio::test]
    async fn nothing_is_fetched_before_it_is_asked_for_and_all_of_it_can_be_removed() {
        let w = world(HEARS);
        let state = w.it.state().await;
        assert_eq!((state["state"].as_str(), state["from"][0].as_str()), (Some("absent"), Some("example.test")));
        assert!(state["size"].as_u64().unwrap() > 7);
        assert!(w.it.hear(sound()).await.is_err());
        assert!(!w.dir.path().join("asked").exists());
        assert_eq!(w.fetched().await["state"], "ready");
        assert_eq!(w.kept(), ["detector.bin", "program", "small.bin"]);
        assert!(!w.it.program_dir().join("whisper-server").exists());
        assert_eq!(w.it.hear(sound()).await.unwrap(), "Byt namn på knappen");
        // What is already there and right is not fetched again.
        assert_eq!(w.fetched().await["state"], "ready");
        assert_eq!(std::fs::read_to_string(w.dir.path().join("asked")).unwrap().lines().count(), 3);
        w.it.remove().await.unwrap();
        assert!(!w.it.dir.exists());
        assert_eq!(w.it.state().await["state"], "absent");
    }

    #[tokio::test]
    async fn a_file_that_is_not_the_right_one_is_thrown_away() {
        for file in ["program", "detector", "model"] {
            let w = world(HEARS);
            // As long as the right one.
            let right = std::fs::read(w.site(file)).unwrap();
            let mut wrong = right.clone();
            *wrong.last_mut().unwrap() ^= 1;
            std::fs::write(w.site(file), wrong).unwrap();
            let state = w.fetched().await;
            assert_eq!(state["state"], "absent", "{file}");
            assert!(state["error"].as_str().unwrap().contains("not the one Styr expects"), "{state}");
            assert!(!w.kept().iter().any(|f| f != "program" && (file == "detector" || f != "detector.bin")), "{file}: {:?}", w.kept());
            assert!(w.it.hear(sound()).await.is_err());
            std::fs::write(w.site(file), right).unwrap();
            assert_eq!(w.fetched().await["state"], "ready", "{file} can be tried again");
        }
    }

    #[tokio::test]
    async fn an_interrupted_download_leaves_nothing_and_can_be_tried_again() {
        let w = world(HEARS);
        std::fs::write(w.site("cut"), "").unwrap();
        let state = w.fetched().await;
        assert_eq!(state["error"], "The download from example.test did not finish. connection lost");
        assert!(w.kept().is_empty());
        std::fs::remove_file(w.site("cut")).unwrap();
        // Left by a server that was killed.
        std::fs::write(w.it.dir.join("model.part"), "half").unwrap();
        std::fs::create_dir(w.it.dir.join("unpack")).unwrap();
        assert_eq!(w.fetched().await["state"], "ready");
        assert_eq!(w.kept(), ["detector.bin", "program", "small.bin"]);
    }

    #[tokio::test]
    async fn removing_stops_a_download() {
        let w = world(HEARS);
        std::fs::write(w.site("slow"), "").unwrap();
        w.it.install().unwrap();
        while !w.it.dir.join("program.part").exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(w.it.state().await["state"], "fetching");
        assert!(w.it.hear(sound()).await.is_err());
        tokio::time::timeout(Duration::from_secs(5), w.it.remove()).await.unwrap().unwrap();
        assert!(!w.it.dir.exists());
        assert_eq!(w.it.state().await["state"], "absent");
    }

    #[tokio::test]
    async fn a_changed_or_added_file_is_never_run() {
        type Change = fn(&Dictation);
        let changes: [Change; 5] = [
            |d| std::fs::write(d.program_dir().join("libggml.so"), "Library").unwrap(),
            |d| std::fs::write(d.program_dir().join("libggml-cpu-new.so"), "").unwrap(),
            |d| script(&d.program_dir().join(NAME), "echo changed"),
            |d| std::fs::write(d.model_file(), "another").unwrap(),
            |d| std::fs::write(d.detector_file(), "another").unwrap(),
        ];
        for change in changes {
            let w = world(HEARS);
            assert_eq!(w.fetched().await["state"], "ready");
            w.it.hear(sound()).await.unwrap();
            change(&w.it);
            assert!(w.it.hear(sound()).await.unwrap_err().to_string().contains("have changed"));
            let state = w.it.state().await;
            assert_eq!(state["state"], "absent");
            assert!(state["error"].as_str().unwrap().contains("have changed"));
            assert_eq!(w.fetched().await["state"], "ready", "a new download puts it right");
        }
    }

    #[tokio::test]
    async fn a_program_that_cannot_start_is_not_kept_and_the_model_is_not_fetched() {
        let w = world("exit 1");
        let state = w.fetched().await;
        assert!(state["error"].as_str().unwrap().contains("cannot start"), "{state}");
        assert!(w.kept().is_empty());
        assert_eq!(std::fs::read_to_string(w.dir.path().join("asked")).unwrap().lines().count(), 1);
    }

    /// whisper.cpp for Windows cannot open a path with letters outside ASCII, as a user's folder can have.
    #[tokio::test]
    async fn the_program_never_sees_the_users_folder() {
        let w = world(
            r#"case "$*" in *--version*) exit 0;; esac
cat > /dev/null; cat ../small.bin ../detector.bin > /dev/null && echo "$*""#,
        );
        w.fetched().await;
        let args = w.it.hear(sound()).await.unwrap();
        assert!(!args.contains(w.dir.path().to_str().unwrap()), "{args}");
        assert!(args.contains("-m ../small.bin") && args.contains("-vm ../detector.bin"), "{args}");
    }

    #[tokio::test]
    async fn what_a_broken_download_left_can_be_removed() {
        let w = world(HEARS);
        assert_eq!(w.it.state().await["left"], false);
        std::fs::write(w.site("model"), "A model").unwrap();
        let state = w.fetched().await;
        assert_eq!((&state["state"], &state["left"]), (&json!("absent"), &json!(true)));
        w.it.remove().await.unwrap();
        assert_eq!(w.it.state().await["left"], false);
    }

    /// What the model writes for a sound without speech is often only dots.
    #[tokio::test]
    async fn signs_without_a_word_are_not_words() {
        for (says, words) in [("..", ""), (" . \n ...", ""), ("35 mm.", "35 mm."), ("Å!", "Å!")] {
            let w = world(&format!("case \"$*\" in *--version*) exit 0;; esac\ncat > /dev/null; printf '{says}'"));
            w.fetched().await;
            assert_eq!(w.it.hear(sound()).await.unwrap(), words, "{says}");
        }
    }

    #[tokio::test]
    async fn sound_that_cannot_be_right_is_refused() {
        let w = world(HEARS);
        w.fetched().await;
        for n in [0, 3, MOST + 2] {
            assert!(w.it.hear(vec![0; n].into()).await.is_err(), "{n}");
        }
        assert!(w.it.hear(vec![0; MOST].into()).await.is_ok());
    }
}
