use super::*;

pub(super) struct Temp(pub(super) PathBuf);
impl Temp {
    pub(super) fn new() -> Self {
        // The desktop sandbox can open %TEMP% but forbids even attribute-only
        // handles on its profile ancestor. Exercise the same full path checks
        // as the picker in a workspace scratch directory instead.
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("wechat-picture-test-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("photos")).unwrap();
        Self(path)
    }

    pub(super) fn folder(&self) -> PathBuf {
        self.0.join("photos")
    }

    pub(super) fn store(&self) -> PathBuf {
        grant_path(&self.0, "https://fixture.invalid", "a")
    }

    fn call(&self, op: &str, args: Value) -> Result<Value, String> {
        execute(&self.store(), op, Args::parse(op, args)?, None, || Ok(()))
    }

    fn pick(&self) -> Value {
        self.select("pick")
    }

    pub(super) fn select(&self, op: &str) -> Value {
        execute(
            &self.store(),
            op,
            Args::parse(op, json!({"scope":"a"})).unwrap(),
            Some(self.folder()),
            || Ok(()),
        )
        .unwrap()
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn persists_private_grant_with_no_paths_or_workspace_events() {
    let temp = Temp::new();
    assert_eq!(temp.call("get", json!({"scope":"a"})).unwrap(), Value::Null);
    let grant = temp.pick();
    let id = &grant["id"];
    assert_eq!(grant, json!({"id":id,"name":"photos"}));
    assert!(Uuid::parse_str(id.as_str().unwrap()).is_ok());
    assert_eq!(
        temp.call("pick", json!({"scope":"a"})).unwrap(),
        Value::Null
    );
    assert_eq!(temp.call("get", json!({"scope":"a"})).unwrap(), grant);
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 2);
    for other in [
        grant_path(&temp.0, "https://fixture.invalid", "b"),
        grant_path(&temp.0, "https://other.invalid", "a"),
        grant_path(
            &temp.0.join("another-profile"),
            "https://fixture.invalid",
            "a",
        ),
    ] {
        assert!(Grant::load(&other).unwrap().is_none());
    }
    let new = temp.pick();
    assert_ne!(new["id"], *id);
    for op in ["list", "remove"] {
        assert_eq!(
            temp.call(op, json!({"scope":"a","id":id})).unwrap_err(),
            STALE
        );
    }
    assert_eq!(temp.call("get", json!({"scope":"a"})).unwrap(), new);
}

#[test]
fn accepts_only_bounded_arguments_and_no_renderer_paths() {
    for scope in [
        "".to_owned(),
        " ".to_owned(),
        "abc\n".to_owned(),
        "汉".repeat(342),
    ] {
        assert!(Args::parse("pick", json!({"scope":scope})).is_err());
    }
    assert!(Args::parse("pick", json!({"scope":"owner","path":"other"})).is_err());
    assert!(Args::parse("list", json!({"scope":"owner","id":".."})).is_err());
    assert!(Args::parse(
        "read",
        json!({"scope":"owner","id":Uuid::new_v4().to_string(),"fileId":"a.jpg"})
    )
    .is_err());
    assert!(Args::parse("write", json!({"scope":"owner"})).is_err());
    let id = Uuid::new_v4().to_string();
    for key in [
        STANDARD.encode([0u8; 31]),
        STANDARD.encode([0u8; 33]),
        "../x".repeat(11),
    ] {
        assert!(Args::parse("lookup", json!({"scope":"a","id":id,"imageKey":key})).is_err());
    }
    let key = STANDARD.encode([0u8; 32]);
    assert!(Args::parse(
        "save",
        json!({"scope":"a","id":id,"imageKey":key,"dataUrl":"x".repeat(MAX_URL+1)})
    )
    .is_err());
    assert!(Args::parse(
        "save",
        json!({"scope":"a","id":id,"imageKey":key,"dataUrl":"a","path":"test.png"})
    )
    .is_err());
    assert!(Args::parse(
        "lookup",
        json!({"scope":"a","id":id,"imageKey":key,"dataUrl":"a"})
    )
    .is_err());
    assert!(Args::parse("pick-save", json!({"scope":"a","id":id})).is_err());
}

fn picture_url(format: ImageFormat, width: u32, height: u32) -> String {
    let mut output = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(width, height)
        .write_to(&mut output, format)
        .unwrap();
    format!(
        "data:{};base64,{}",
        format.to_mime_type(),
        STANDARD.encode(output.into_inner())
    )
}

#[test]
fn saving_needs_a_new_explicit_grant_and_a_current_document() {
    let temp = Temp::new();
    let old = temp.pick();
    let key = STANDARD.encode([1u8; 32]);
    let url = picture_url(ImageFormat::Png, 320, 180);
    let input = json!({"scope":"a","id":old["id"],"imageKey":key,"dataUrl":url});
    assert!(!fs::read_to_string(temp.store()).unwrap().contains("saved"));
    assert_eq!(temp.call("save", input.clone()).unwrap_err(), READ_ONLY);
    assert_eq!(
        temp.call("pick-save", json!({"scope":"a"})).unwrap(),
        Value::Null
    );
    assert_eq!(temp.call("get", json!({"scope":"a"})).unwrap(), old);
    let grant = temp.select("pick-save");
    assert_eq!(grant["writable"], true);
    assert_eq!(temp.call("get", json!({"scope":"a"})).unwrap(), grant);
    assert_eq!(temp.call("save", input).unwrap_err(), STALE);
    let args = Args::parse(
        "save",
        json!({"scope":"a","id":grant["id"],"imageKey":key,"dataUrl":url}),
    )
    .unwrap();
    assert_eq!(
        execute(&temp.store(), "save", args, None, || Err(STALE.into())).unwrap_err(),
        STALE
    );
    assert_eq!(fs::read_dir(temp.folder()).unwrap().count(), 0);
    assert_eq!(temp.pick().get("writable"), None);
}

#[test]
fn saved_pictures_are_deduplicated_checked_and_retrievable_without_a_listing() {
    for format in [ImageFormat::Png, ImageFormat::Jpeg] {
        let temp = Temp::new();
        let grant = temp.select("pick-save");
        let id = &grant["id"];
        let key = STANDARD.encode([255u8; 32]);
        let url = picture_url(format, 360, 240);
        let input = json!({"scope":"a","id":id,"imageKey":key,"dataUrl":url});
        let find = json!({"scope":"a","id":id,"imageKey":key});
        assert_eq!(temp.call("lookup", find.clone()).unwrap(), Value::Null);
        assert_eq!(temp.call("save", input.clone()).unwrap(), true);
        assert_eq!(temp.call("save", input.clone()).unwrap(), true);
        assert_eq!(fs::read_dir(temp.folder()).unwrap().count(), 1);
        let path = fs::read_dir(temp.folder())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(image::guess_format(&bytes).unwrap(), format);
        assert_eq!(image::image_dimensions(&path).unwrap(), (360, 240));
        let data_url = format!(
            "data:{};base64,{}",
            format.to_mime_type(),
            STANDARD.encode(&bytes)
        );
        assert_eq!(temp.call("lookup", find.clone()).unwrap(), data_url);
        assert_eq!(
            temp.call(
                "lookup",
                json!({"scope":"a","id":id,"imageKey":STANDARD.encode([1u8;32])})
            )
            .unwrap(),
            Value::Null
        );
        let list = temp.call("list", json!({"scope":"a","id":id})).unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert_eq!(
            temp.call("read", json!({"scope":"a","id":id,"fileId":list[0]["id"]}))
                .unwrap(),
            STANDARD.encode(&bytes)
        );
        let outside = temp.0.join("outside");
        fs::hard_link(&path, &outside).unwrap();
        assert_eq!(temp.call("lookup", find.clone()).unwrap(), Value::Null);
        assert!(temp.call("save", input.clone()).is_err());
        fs::remove_file(outside).unwrap();
        image::DynamicImage::new_rgb8(180, 200).save(&path).unwrap();
        let replacement = fs::read(&path).unwrap();
        assert_eq!(temp.call("lookup", find.clone()).unwrap(), Value::Null);
        assert!(temp.call("save", input).is_err());
        assert_eq!(fs::read(&path).unwrap(), replacement);
        assert_eq!(
            temp.call("remove", json!({"scope":"a","id":id})).unwrap(),
            true
        );
        assert_eq!(temp.call("lookup", find).unwrap_err(), STALE);
        assert!(path.is_file());
    }
}

#[test]
fn reselecting_a_picture_folder_rechecks_bytes_and_never_overwrites_existing_files() {
    for different in [false, true] {
        let temp = Temp::new();
        let id = temp.select("pick-save")["id"].clone();
        let key = STANDARD.encode([11u8; 32]);
        let url = picture_url(ImageFormat::Png, 360, 240);
        let mut input = json!({"scope":"a","id":id,"imageKey":key,"dataUrl":url});
        temp.call("save", input.clone()).unwrap();
        let original = fs::read_dir(temp.folder())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let bytes = fs::read(&original).unwrap();
        temp.select("pick");
        let new_id = temp.select("pick-save")["id"].clone();
        let find = json!({"scope":"a","id":new_id,"imageKey":key});
        assert_eq!(temp.call("lookup", find.clone()).unwrap(), Value::Null);
        input["id"] = new_id;
        if different {
            input["dataUrl"] = json!(picture_url(ImageFormat::Png, 480, 320));
        }
        let link = temp.0.join("outside");
        fs::hard_link(&original, &link).unwrap();
        assert!(temp.call("save", input.clone()).is_err());
        fs::remove_file(link).unwrap();
        assert_eq!(temp.call("save", input.clone()).unwrap(), true);
        assert_eq!(temp.call("save", input.clone()).unwrap(), true);
        assert_eq!(
            fs::read_dir(temp.folder()).unwrap().count(),
            if different { 2 } else { 1 }
        );
        assert_eq!(fs::read(original).unwrap(), bytes);
        let (_, expected) = viewer_copy(input["dataUrl"].as_str().unwrap()).unwrap();
        assert_eq!(
            temp.call("lookup", find).unwrap(),
            format!("data:image/png;base64,{}", STANDARD.encode(expected))
        );
    }
}

#[test]
fn rejects_fake_thumbnails_redirects_and_non_image_payloads() {
    let temp = Temp::new();
    let grant = temp.select("pick-save");
    let key = STANDARD.encode([9u8; 32]);
    let good = picture_url(ImageFormat::Png, 320, 180);
    let save = |url: &str| {
        temp.call(
            "save",
            json!({"scope":"a","id":grant["id"],"imageKey":key,"dataUrl":url}),
        )
    };
    for bad in [
        "data:image/jpeg;base64,/9j/".into(),
        "data:image/png;base64,iVBORw0KGgo=".into(),
        good.replace("image/png", "image/jpeg"),
        good.replace("image/png", "text/plain"),
        picture_url(ImageFormat::Png, 32, 32),
        picture_url(ImageFormat::Png, 10_001, 48),
    ] {
        assert!(save(&bad).is_err());
    }
    assert_eq!(fs::read_dir(temp.folder()).unwrap().count(), 0);
    let old = temp.0.join("old");
    fs::rename(temp.folder(), &old).unwrap();
    junction::create(&old, temp.folder()).unwrap();
    assert_eq!(save(&good).unwrap_err(), UNAVAILABLE);
    assert_eq!(fs::read_dir(&old).unwrap().count(), 0);
    junction::delete(temp.folder()).unwrap();
}

#[test]
fn only_lists_and_reads_regular_top_level_matching_images() {
    let temp = Temp::new();
    let root = temp.folder();
    let png = root.join("照片.PNG");
    let jpeg = root.join("face.JPeG");
    let photo = image::DynamicImage::new_rgb8(12, 10);
    photo.save(&png).unwrap();
    photo.save(&jpeg).unwrap();
    fs::copy(&png, root.join("mismatch.jpg")).unwrap();
    fs::copy(&png, root.join("wrong.dat")).unwrap();
    fs::write(root.join("spoof.png"), b"\x89PNG\r\n\x1a\nnot an image").unwrap();
    fs::create_dir(root.join("other")).unwrap();
    fs::copy(&png, root.join("other").join("nested.png")).unwrap();
    fs::copy(&jpeg, temp.0.join("outside.jpg")).unwrap();
    fs::hard_link(temp.0.join("outside.jpg"), root.join("hardlink.jpg")).unwrap();
    let large = root.join("large.jpg");
    fs::copy(&jpeg, &large).unwrap();
    OpenOptions::new()
        .write(true)
        .open(large)
        .unwrap()
        .set_len(MAX_BYTES + 1)
        .unwrap();
    let grant = temp.pick();
    let id = &grant["id"];
    let request = json!({"scope":"a","id":id});
    let files = temp.call("list", request.clone()).unwrap();
    assert_eq!(files.as_array().unwrap().len(), 2);
    for (file, mime) in [(&png, "image/png"), (&jpeg, "image/jpeg")] {
        let bytes = fs::read(file).unwrap();
        let item = files
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["type"] == mime)
            .unwrap();
        let token = &item["id"];
        assert_eq!(*item, json!({"id":token,"type":mime,"size":bytes.len()}));
        let read = json!({"scope":"a","id":id,"fileId":token});
        assert_eq!(
            temp.call("read", read.clone()).unwrap(),
            STANDARD.encode(bytes)
        );
        let mut changed = fs::read(file).unwrap();
        let index = changed.len() - 1;
        changed[index] ^= 1;
        fs::write(file, changed).unwrap();
        assert_eq!(temp.call("read", read).unwrap_err(), CHANGED);
    }
    assert!(temp
        .call("read", json!({"scope":"a","id":id,"fileId":"0".repeat(64)}))
        .is_err());
    assert_eq!(temp.call("remove", request.clone()).unwrap(), true);
    assert_eq!(temp.call("list", request).unwrap_err(), STALE);
    assert_eq!(temp.call("get", json!({"scope":"a"})).unwrap(), Value::Null);
    assert!(png.is_file() && jpeg.is_file());
}

#[test]
fn vanished_replaced_and_redirected_folders_require_reselection() {
    let temp = Temp::new();
    let grant = temp.pick();
    let request = json!({"scope":"a","id":grant["id"]});
    let old = temp.0.join("old");
    fs::rename(temp.folder(), &old).unwrap();
    assert_eq!(temp.call("list", request.clone()).unwrap_err(), UNAVAILABLE);
    assert_eq!(temp.call("get", json!({"scope":"a"})).unwrap(), grant);
    fs::create_dir(temp.folder()).unwrap();
    assert_eq!(temp.call("list", request.clone()).unwrap_err(), UNAVAILABLE);
    fs::remove_dir(temp.folder()).unwrap();
    junction::create(&old, temp.folder()).unwrap();
    assert_eq!(temp.call("list", request.clone()).unwrap_err(), UNAVAILABLE);
    fs::create_dir(old.join("nested")).unwrap();
    assert!(open_folder(&temp.folder().join("nested")).is_err());
    junction::delete(temp.folder()).unwrap();
    assert_eq!(temp.call("remove", request).unwrap(), true);
    assert!(old.is_dir());
}

#[test]
fn scan_limits_total_files_and_bytes() {
    let temp = Temp::new();
    let root = temp.folder();
    let image = root.join("sample.png");
    image::DynamicImage::new_rgb8(1, 1).save(&image).unwrap();
    let bytes = fs::read(&image).unwrap();
    for i in 0..MAX_FILES {
        fs::write(root.join(format!("{i}.png")), &bytes).unwrap();
    }
    let grant = temp.pick();
    let files = temp
        .call("list", json!({"scope":"a","id":grant["id"]}))
        .unwrap();
    assert_eq!(files.as_array().unwrap().len(), MAX_FILES);
    let saved = Grant::load(&temp.store()).unwrap().unwrap();
    let mut budget = bytes.len() as u64;
    assert!(picture(&saved, Path::new("sample.png"), &mut budget).is_some());
    assert_eq!(budget, 0);
    assert!(picture(&saved, Path::new("sample.png"), &mut budget).is_none());
    budget = MAX_BYTES;
    assert!(picture(&saved, Path::new("..\\sample.png"), &mut budget).is_none());
}
