//! Trusted development producer. Package bytes are data, never an execution grant.
#[cfg(windows)]
mod producer {
    use diy_ime2_nodes::node::{NodeDefinition, Registry};
    use serde_json::{Value, json};
    use std::{
        collections::BTreeSet,
        fs::{self, File, OpenOptions},
        io::{Read, Write},
        os::windows::ffi::OsStrExt,
        path::{Path, PathBuf},
    };
    use windows_sys::Win32::{Security::Cryptography::*, Storage::FileSystem::MoveFileW};
    const MAX_MODULE: usize = 64 * 1024 * 1024;
    const MAX_MANIFEST: usize = 1024 * 1024;
    const MAX_TOTAL: usize = 512 * 1024 * 1024;
    const LOCK: &[u8] = include_bytes!("../Cargo.lock");
    const PROVENANCE: &[u8] = include_bytes!("../migration-provenance.json");
    const INVENTORY: &[u8] = include_bytes!("../docs/legacy-node-inventory.json");
    fn invalid(message: &str) -> String {
        message.into()
    }
    pub fn digest(bytes: &[u8]) -> Result<String, String> {
        struct Algorithm(BCRYPT_ALG_HANDLE);
        impl Drop for Algorithm {
            fn drop(&mut self) {
                unsafe {
                    BCryptCloseAlgorithmProvider(self.0, 0);
                }
            }
        }
        let name: Vec<u16> = "SHA256\0".encode_utf16().collect();
        let mut provider = std::ptr::null_mut();
        if unsafe { BCryptOpenAlgorithmProvider(&mut provider, name.as_ptr(), std::ptr::null(), 0) }
            < 0
        {
            return Err(invalid("SHA256 provider unavailable"));
        }
        let provider = Algorithm(provider);
        let length =
            u32::try_from(bytes.len()).map_err(|_| invalid("digest input exceeds limit"))?;
        let mut result = [0u8; 32];
        if unsafe {
            BCryptHash(
                provider.0,
                std::ptr::null(),
                0,
                bytes.as_ptr(),
                length,
                result.as_mut_ptr(),
                32,
            )
        } < 0
        {
            return Err(invalid("SHA256 failed"));
        }
        Ok(result.iter().map(|b| format!("{b:02x}")).collect())
    }
    fn hex(value: &str, length: usize) -> bool {
        value.len() == length
            && value
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    }
    fn identifier(value: &str) -> bool {
        !value.is_empty()
            && value.len() <= 128
            && !value.starts_with('.')
            && !value.ends_with('.')
            && value
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c))
    }
    fn output_name(name: &std::ffi::OsStr) -> bool {
        let Some(name) = name.to_str() else {
            return false;
        };
        if name.is_empty()
            || name.len() > 256
            || name.ends_with('.')
            || name.ends_with(' ')
            || name
                .chars()
                .any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
        {
            return false;
        }
        let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
        !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) && !((stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(
                &stem[3..],
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            ))
    }
    fn encode(value: &impl serde::Serialize) -> Result<Vec<u8>, String> {
        serde_json::to_vec(value).map_err(|_| invalid("metadata encoding failed"))
    }
    struct Item {
        file: String,
        manifest: Vec<u8>,
        info: Value,
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Distribution {
        Bundled,
        Optional,
    }
    impl Distribution {
        fn index_file(self) -> &'static str {
            match self {
                Self::Bundled => "official-index.json",
                Self::Optional => "optional-index.json",
            }
        }
    }
    fn items(
        module: &[u8],
        expected: &str,
        commit: &str,
        distribution: Distribution,
    ) -> Result<(Vec<Item>, Value), String> {
        if !hex(expected, 64)
            || !hex(commit, 40)
            || module.len() > MAX_MODULE
            || !module.starts_with(b"\0asm\x01\0\0\0")
            || digest(module)? != expected
        {
            return Err(invalid(
                "invalid module, expected digest or source identity",
            ));
        }
        let baseline: Value =
            serde_json::from_slice(INVENTORY).map_err(|_| invalid("invalid compiled inventory"))?;
        let known = baseline["nodes"]
            .as_array()
            .ok_or_else(|| invalid("invalid compiled inventory"))?;
        let expected_kinds: BTreeSet<_> = known
            .iter()
            .filter(|n| n["registered"] == true && n["classification"] != "system")
            .map(|n| n["definition"]["kind"].as_str().unwrap_or("").to_owned())
            .collect();
        if expected_kinds.len() != 48 {
            return Err(invalid("official registered inventory differs"));
        }
        let mut registry = Registry::new();
        match distribution {
            Distribution::Bundled => diy_ime2_nodes::register_nodes(&mut registry),
            Distribution::Optional => {
                #[cfg(feature = "adopted-optional")]
                {
                    diy_ime2_nodes::opt_in::register_adopted(&mut registry)
                }
                #[cfg(not(feature = "adopted-optional"))]
                return Err(invalid(
                    "optional producer needs the adopted-optional feature",
                ));
            }
        }
        .map_err(|_| invalid("official registry unavailable"))?;
        let definitions: Vec<NodeDefinition> = registry.definitions().cloned().collect();
        let actual_kinds: BTreeSet<_> = definitions.iter().map(|d| d.kind.clone()).collect();
        let valid_inventory = match distribution {
            Distribution::Bundled => definitions.len() == 48 && actual_kinds == expected_kinds,
            Distribution::Optional => {
                definitions.len() == 8
                    && actual_kinds.len() == 8
                    && actual_kinds.is_disjoint(&expected_kinds)
                    && definitions.iter().all(|definition| definition.version == 1)
            }
        };
        if !valid_inventory {
            return Err(invalid(
                "official registry differs from registered inventory",
            ));
        }
        let mut result = Vec::new();
        let mut total = 0usize;
        for definition in definitions {
            let kind = &definition.kind;
            if !identifier(kind)
                || matches!(
                    kind.as_str(),
                    "input.text" | "demo.packet" | "e2e.input" | "e2e.output"
                )
            {
                return Err(invalid("invalid official processing kind"));
            }
            let (class, status) = match distribution {
                Distribution::Bundled => {
                    let entry = known
                        .iter()
                        .find(|n| n["definition"]["kind"] == *kind)
                        .ok_or_else(|| invalid("missing inventory definition"))?;
                    if serde_json::to_value(&definition)
                        .map_err(|_| invalid("definition encoding failed"))?
                        != entry["definition"]
                    {
                        return Err(invalid(
                            "registered definition differs from frozen inventory",
                        ));
                    }
                    (
                        entry["classification"]
                            .as_str()
                            .ok_or_else(|| invalid("classification missing"))?,
                        entry["status"]
                            .as_str()
                            .ok_or_else(|| invalid("status missing"))?,
                    )
                }
                Distribution::Optional => ("primitive", "adopted"),
            };
            let package_id = format!("official.{kind}");
            let capabilities = if kind == "text.dictionary-exact" {
                json!([{"id":"dictionary.read","binding":"dictionary"}])
            } else {
                json!([])
            };
            let manifest = encode(
                &json!({"packageId":package_id,"version":format!("{}+g{commit}",env!("CARGO_PKG_VERSION")),"displayName":kind,"runtime":"wasm32","guestApiVersion":1,"node":definition,"moduleSha256":expected,"capabilities":capabilities}),
            )?;
            if manifest.len() > MAX_MANIFEST {
                return Err(invalid("official manifest exceeds limit"));
            }
            let bytes = frame(&manifest, module)?;
            total = total
                .checked_add(bytes.len())
                .ok_or_else(|| invalid("aggregate length overflow"))?;
            if total > MAX_TOTAL {
                return Err(invalid("official distribution exceeds aggregate limit"));
            }
            let file = format!("{kind}.diynode");
            let info = json!({"file":file,"packageId":package_id,"sha256":digest(&bytes)?,"bytes":bytes.len(),"kind":kind,"nodeVersion":definition.version,"classification":class,"status":status});
            result.push(Item {
                file,
                manifest,
                info,
            });
        }
        result.sort_by(|a, b| a.file.cmp(&b.file));
        let index = json!({"formatVersion":1,"source":{"repository":"pitapa79/DIY_IME_node","commit":commit,"cargoLockSha256":digest(LOCK)?,"migrationProvenanceSha256":digest(PROVENANCE)?,"inventorySha256":digest(INVENTORY)?},"module":{"sha256":expected,"bytes":module.len(),"guestApiVersion":1},"packageBytes":total,"packages":result.iter().map(|i|&i.info).collect::<Vec<_>>()});
        Ok((result, index))
    }
    fn frame(manifest: &[u8], module: &[u8]) -> Result<Vec<u8>, String> {
        let length =
            u32::try_from(manifest.len()).map_err(|_| invalid("manifest length overflow"))?;
        let mut bytes = Vec::with_capacity(24 + manifest.len() + module.len());
        bytes.extend_from_slice(b"DIY2NODE");
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&length.to_le_bytes());
        bytes.extend_from_slice(&(module.len() as u64).to_le_bytes());
        bytes.extend_from_slice(manifest);
        bytes.extend_from_slice(module);
        Ok(bytes)
    }
    struct Staged {
        path: PathBuf,
        files: Vec<PathBuf>,
        published: bool,
    }
    impl Staged {
        fn new(parent: &Path) -> Result<Self, String> {
            let mut random = [0u8; 16];
            if unsafe {
                BCryptGenRandom(
                    std::ptr::null_mut(),
                    random.as_mut_ptr(),
                    16,
                    BCRYPT_USE_SYSTEM_PREFERRED_RNG,
                )
            } < 0
            {
                return Err(invalid("staging nonce unavailable"));
            }
            let name: String = random.iter().map(|b| format!("{b:02x}")).collect();
            let path = parent.join(format!(".diyime-official-{name}"));
            if path.parent() != Some(parent) {
                return Err(invalid("invalid staging containment"));
            }
            fs::create_dir(&path).map_err(|_| invalid("could not create staging directory"))?;
            Ok(Self {
                path,
                files: Vec::new(),
                published: false,
            })
        }
        fn write(&mut self, name: &str, bytes: &[u8]) -> Result<(), String> {
            let path = self.path.join(name);
            if path.parent() != Some(self.path.as_path()) {
                return Err(invalid("invalid output containment"));
            }
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(|_| invalid("could not create staged file"))?;
            self.files.push(path);
            file.write_all(bytes)
                .and_then(|_| file.sync_all())
                .map_err(|_| invalid("could not write complete staged file"))
        }
        fn publish(&mut self, parent: &Path, target: &Path) -> Result<(), String> {
            if self.path.parent() != Some(parent)
                || target.parent() != Some(parent)
                || self.path == target
            {
                return Err(invalid("invalid publication containment"));
            }
            let old: Vec<u16> = self.path.as_os_str().encode_wide().chain(Some(0)).collect();
            let new: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
            // MoveFileW never replaces an existing destination. All files are synced.
            if unsafe { MoveFileW(old.as_ptr(), new.as_ptr()) } == 0 {
                return Err(invalid(
                    "publication refused; output exists or storage unavailable",
                ));
            }
            self.published = true;
            Ok(())
        }
    }
    impl Drop for Staged {
        fn drop(&mut self) {
            if self.published {
                return;
            }
            for path in &self.files {
                if path.parent() == Some(self.path.as_path()) {
                    let _ = fs::remove_file(path);
                }
            }
            let _ = fs::remove_dir(&self.path);
        }
    }
    fn produce(
        module: &[u8],
        expected: &str,
        commit: &str,
        output: &Path,
        distribution: Distribution,
    ) -> Result<Value, String> {
        let (items, index) = items(module, expected, commit, distribution)?;
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let parent = parent
            .canonicalize()
            .map_err(|_| invalid("output parent unavailable"))?;
        let name = output
            .file_name()
            .filter(|n| output_name(n))
            .ok_or_else(|| invalid("invalid output name"))?;
        let target = parent.join(name);
        if target.exists() || fs::symlink_metadata(&target).is_ok() {
            return Err(invalid("output already exists; refusing overwrite"));
        }
        let mut staged = Staged::new(&parent)?;
        for item in items {
            staged.write(&item.file, &frame(&item.manifest, module)?)?;
        }
        staged.write(distribution.index_file(), &encode(&index)?)?;
        staged.publish(&parent, &target)?;
        Ok(index)
    }
    /// Approved service Nodes that live in their own crates, with the
    /// definition their module answers (checked by the crate's own tests).
    #[cfg(feature = "adopted-optional")]
    const SERVICE_DEFINITIONS: &[(&str, &[u8])] = &[
        (
            "experimental.dictionary-exact-merge",
            include_bytes!("../wasm/dictionary-exact-merge/definition.json"),
        ),
        (
            "experimental.learning-rerank",
            include_bytes!("../wasm/learning-rerank/definition.json"),
        ),
        (
            "text.dictionary-lattice",
            include_bytes!("../wasm/dictionary-lattice/definition.json"),
        ),
        (
            "text.zenzai-convert",
            include_bytes!("../wasm/zenzai-convert/definition.json"),
        ),
    ];
    /// The authority each independent release requests. Every other kind requests none.
    #[cfg(feature = "adopted-optional")]
    fn release_capabilities(kind: &str) -> Value {
        match kind {
            "text.dictionary-exact" => json!([{"id":"dictionary.read","binding":"dictionary"}]),
            // Several files of one declared set (pitapa79/DIY_IME #424), consented per file.
            "text.dictionary-lattice" => json!([{"id":"dictionary.read","binding":"lattice"}]),
            // Local inference only (pitapa79/DIY_IME #310); the Host asks for separate consent.
            "text.zenzai-convert" => json!([{"id":"inference.use","binding":"zenz"}]),
            _ => json!([]),
        }
    }
    #[cfg(feature = "adopted-optional")]
    /// One approved independent release from `releases/node-releases.json`.
    struct Release {
        kind: String,
        version: String,
        module_sha256: String,
        module_bytes: usize,
        package_sha256: Option<String>,
    }
    #[cfg(feature = "adopted-optional")]
    fn semver(value: &str) -> bool {
        let parts: Vec<_> = value.split('.').collect();
        parts.len() == 3
            && parts.iter().all(|part| {
                !part.is_empty()
                    && part.len() <= 9
                    && part.bytes().all(|c| c.is_ascii_digit())
                    && (part.len() == 1 || !part.starts_with('0'))
            })
    }
    #[cfg(feature = "adopted-optional")]
    fn releases(ledger: &[u8]) -> Result<Vec<Release>, String> {
        let ledger: Value =
            serde_json::from_slice(ledger).map_err(|_| invalid("invalid release ledger"))?;
        let entries = ledger["releases"]
            .as_array()
            .filter(|_| ledger["formatVersion"] == 1)
            .ok_or_else(|| invalid("unsupported release ledger"))?;
        let mut result = Vec::new();
        for entry in entries {
            let text = |name: &str| entry[name].as_str().unwrap_or("").to_owned();
            let release = Release {
                kind: text("kind"),
                version: text("version"),
                module_sha256: text("moduleSha256"),
                module_bytes: entry["moduleBytes"].as_u64().unwrap_or(0) as usize,
                package_sha256: match &entry["packageSha256"] {
                    Value::Null => None,
                    value => Some(value.as_str().unwrap_or("").to_owned()),
                },
            };
            if !identifier(&release.kind)
                || !semver(&release.version)
                || !hex(&release.module_sha256, 64)
                || release.module_bytes == 0
                || release.module_bytes > MAX_MODULE
                || release
                    .package_sha256
                    .as_deref()
                    .is_some_and(|hash| !hex(hash, 64))
                || result
                    .last()
                    .is_some_and(|last: &Release| last.kind >= release.kind)
            {
                return Err(invalid("release ledger entry is invalid or unsorted"));
            }
            result.push(release);
        }
        Ok(result)
    }
    /// A packaged item with its own module bytes.
    #[cfg(feature = "adopted-optional")]
    type Packaged = (Item, Vec<u8>);
    #[cfg(feature = "adopted-optional")]
    /// Independent mode: one module per kind, versions from the release ledger.
    /// Package bytes carry no source commit, so a kind whose module did not
    /// change reproduces its previous package byte for byte.
    fn independent_items(
        ledger: &[u8],
        modules: &std::collections::BTreeMap<String, Vec<u8>>,
        commit: &str,
    ) -> Result<(Vec<Packaged>, Value), String> {
        if !hex(commit, 40) {
            return Err(invalid("invalid source identity"));
        }
        let baseline: Value =
            serde_json::from_slice(INVENTORY).map_err(|_| invalid("invalid compiled inventory"))?;
        let known = baseline["nodes"]
            .as_array()
            .ok_or_else(|| invalid("invalid compiled inventory"))?;
        let mut definitions = std::collections::BTreeMap::new();
        let mut registry = Registry::new();
        diy_ime2_nodes::register_nodes(&mut registry)
            .map_err(|_| invalid("official registry unavailable"))?;
        for definition in registry.definitions() {
            let entry = known
                .iter()
                .find(|n| {
                    n["definition"]["kind"] == *definition.kind
                        && n["registered"] == true
                        && n["classification"] != "system"
                })
                .ok_or_else(|| invalid("missing inventory definition"))?;
            if serde_json::to_value(definition).map_err(|_| invalid("definition encoding"))?
                != entry["definition"]
            {
                return Err(invalid(
                    "registered definition differs from frozen inventory",
                ));
            }
            let class = entry["classification"].as_str().unwrap_or("").to_owned();
            let status = entry["status"].as_str().unwrap_or("").to_owned();
            definitions.insert(
                definition.kind.clone(),
                (entry["definition"].clone(), class, status),
            );
        }
        if definitions.len() != 48 {
            return Err(invalid("official registered inventory differs"));
        }
        let mut adopted = Registry::new();
        diy_ime2_nodes::opt_in::register_adopted(&mut adopted)
            .map_err(|_| invalid("adopted registry unavailable"))?;
        for definition in adopted.definitions() {
            let value =
                serde_json::to_value(definition).map_err(|_| invalid("definition encoding"))?;
            if definition.version != 1
                || definitions
                    .insert(
                        definition.kind.clone(),
                        (value, "primitive".into(), "adopted".into()),
                    )
                    .is_some()
            {
                return Err(invalid("adopted registry differs"));
            }
        }
        // Service Nodes built from their own crates. The release build proves
        // that the actual module answers with exactly this definition.
        for (kind, definition) in SERVICE_DEFINITIONS {
            let value: Value = serde_json::from_slice(definition)
                .map_err(|_| invalid("invalid service definition"))?;
            if value["kind"] != *kind
                || value["version"] != 1
                || definitions
                    .insert((*kind).into(), (value, "service".into(), "adopted".into()))
                    .is_some()
            {
                return Err(invalid("service definition differs"));
            }
        }
        if definitions.len() != 60 {
            return Err(invalid("approved inventory differs"));
        }
        let releases = releases(ledger)?;
        if releases.len() != definitions.len()
            || releases
                .iter()
                .zip(definitions.keys())
                .any(|(release, kind)| &release.kind != kind)
            || modules.len() != releases.len()
        {
            return Err(invalid(
                "release ledger and modules must list exactly the approved kinds",
            ));
        }
        let mut result = Vec::new();
        let mut total = 0usize;
        for release in releases {
            let kind = &release.kind;
            let (definition, class, status) = &definitions[kind];
            let module = modules
                .get(kind)
                .ok_or_else(|| invalid("module missing for a ledger kind"))?;
            if module.len() != release.module_bytes
                || !module.starts_with(b"\0asm\x01\0\0\0")
                || digest(module)? != release.module_sha256
            {
                return Err(format!(
                    "module of {kind} differs from the release ledger; update the ledger"
                ));
            }
            let package_id = format!("official.{kind}");
            let capabilities = release_capabilities(kind);
            let manifest = encode(
                &json!({"packageId":package_id,"version":release.version,"displayName":kind,"runtime":"wasm32","guestApiVersion":1,"node":definition,"moduleSha256":release.module_sha256,"capabilities":capabilities}),
            )?;
            if manifest.len() > MAX_MANIFEST {
                return Err(invalid("official manifest exceeds limit"));
            }
            let bytes = frame(&manifest, module)?;
            let package_sha256 = digest(&bytes)?;
            if release
                .package_sha256
                .as_ref()
                .is_some_and(|expected| *expected != package_sha256)
            {
                return Err(format!(
                    "package of {kind} differs from the release ledger; update the ledger"
                ));
            }
            total = total
                .checked_add(bytes.len())
                .ok_or_else(|| invalid("aggregate length overflow"))?;
            if total > MAX_TOTAL {
                return Err(invalid("distribution exceeds aggregate limit"));
            }
            let file = format!("{kind}.diynode");
            let info = json!({"file":file,"packageId":package_id,"version":release.version,"sha256":package_sha256,"bytes":bytes.len(),"kind":kind,"nodeVersion":definition["version"],"classification":class,"status":status,"module":{"sha256":release.module_sha256,"bytes":module.len(),"guestApiVersion":1}});
            result.push((
                Item {
                    file,
                    manifest,
                    info,
                },
                module.clone(),
            ));
        }
        let index = json!({"formatVersion":2,"source":{"repository":"pitapa79/DIY_IME_node","commit":commit,"cargoLockSha256":digest(LOCK)?,"migrationProvenanceSha256":digest(PROVENANCE)?,"inventorySha256":digest(INVENTORY)?,"releaseLedgerSha256":digest(ledger)?},"packageBytes":total,"packages":result.iter().map(|(i,_)|&i.info).collect::<Vec<_>>()});
        Ok((result, index))
    }
    #[cfg(feature = "adopted-optional")]
    fn independent(
        ledger: &Path,
        modules: &Path,
        commit: &str,
        output: &Path,
    ) -> Result<Value, String> {
        let mut ledger_bytes = Vec::new();
        File::open(ledger)
            .and_then(|f| {
                f.take(MAX_MANIFEST as u64 + 1)
                    .read_to_end(&mut ledger_bytes)
            })
            .map_err(|_| invalid("release ledger unavailable"))?;
        let mut loaded = std::collections::BTreeMap::new();
        for release in releases(&ledger_bytes)? {
            let mut module = Vec::new();
            File::open(modules.join(format!("{}.wasm", release.kind)))
                .and_then(|f| f.take(MAX_MODULE as u64 + 1).read_to_end(&mut module))
                .map_err(|_| format!("module of {} unavailable", release.kind))?;
            loaded.insert(release.kind, module);
        }
        let (items, index) = independent_items(&ledger_bytes, &loaded, commit)?;
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let parent = parent
            .canonicalize()
            .map_err(|_| invalid("output parent unavailable"))?;
        let name = output
            .file_name()
            .filter(|n| output_name(n))
            .ok_or_else(|| invalid("invalid output name"))?;
        let target = parent.join(name);
        if target.exists() || fs::symlink_metadata(&target).is_ok() {
            return Err(invalid("output already exists; refusing overwrite"));
        }
        let mut staged = Staged::new(&parent)?;
        for (item, module) in &items {
            staged.write(&item.file, &frame(&item.manifest, module)?)?;
        }
        staged.write("node-release-index.json", &encode(&index)?)?;
        staged.publish(&parent, &target)?;
        Ok(index)
    }
    #[cfg(not(feature = "adopted-optional"))]
    fn run_independent(_: &[std::ffi::OsString]) -> Result<(), String> {
        Err(invalid(
            "independent releases need the adopted-optional feature",
        ))
    }
    #[cfg(feature = "adopted-optional")]
    fn run_independent(args: &[std::ffi::OsString]) -> Result<(), String> {
        let [_, ledger, modules, commit, output] = args else {
            return Err(invalid(
                "usage: official_packages --independent LEDGER MODULE_DIRECTORY SOURCE_COMMIT NEW_OUTPUT_DIRECTORY",
            ));
        };
        let commit = commit
            .to_str()
            .ok_or_else(|| invalid("invalid source argument"))?;
        let index = independent(
            Path::new(ledger),
            Path::new(modules),
            commit,
            Path::new(output),
        )?;
        println!(
            "{}",
            json!({"packages":index["packages"].as_array().map(Vec::len),"sourceCommit":commit,"indexSha256":digest(&encode(&index)?)?})
        );
        Ok(())
    }
    pub fn run() -> Result<(), String> {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        if args.first().is_some_and(|mode| mode == "--independent") {
            return run_independent(&args);
        }
        let distribution = match args.as_slice() {
            [_, _, _, _] => Distribution::Bundled,
            [_, _, _, _, mode] if mode == "--adopted-optional" => Distribution::Optional,
            _ => {
                return Err(invalid(
                    "usage: official_packages MODULE EXPECTED_SHA256 SOURCE_COMMIT NEW_OUTPUT_DIRECTORY [--adopted-optional]",
                ));
            }
        };
        let expected = args[1]
            .to_str()
            .ok_or_else(|| invalid("invalid digest argument"))?;
        let commit = args[2]
            .to_str()
            .ok_or_else(|| invalid("invalid source argument"))?;
        let mut module = Vec::new();
        File::open(&args[0])
            .and_then(|f| f.take(MAX_MODULE as u64 + 1).read_to_end(&mut module))
            .map_err(|_| invalid("module unavailable"))?;
        let index = produce(&module, expected, commit, Path::new(&args[3]), distribution)?;
        println!(
            "{}",
            json!({"packages":index["packages"].as_array().map(Vec::len),"moduleSha256":expected,"sourceCommit":commit,"indexSha256":digest(&encode(&index)?)?})
        );
        Ok(())
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn sha256_matches_known_vector_and_frames_match_the_published_format() {
            assert_eq!(
                digest(b"abc").unwrap(),
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
            );
            let manifest = b"{}";
            let module = b"\0asm\x01\0\0\0";
            let bytes = frame(manifest, module).unwrap();
            assert_eq!(&bytes[..8], b"DIY2NODE");
            assert_eq!(u32::from_le_bytes(bytes[8..12].try_into().unwrap()), 1);
            assert_eq!(u32::from_le_bytes(bytes[12..16].try_into().unwrap()), 2);
            assert_eq!(u64::from_le_bytes(bytes[16..24].try_into().unwrap()), 8);
            assert_eq!(&bytes[24..26], manifest);
            assert_eq!(&bytes[26..], module);
        }
        #[test]
        fn packages_are_deterministic_registered_only_and_have_exact_dictionary_requests() {
            let module = b"\0asm\x01\0\0\0";
            let hash = digest(module).unwrap();
            let commit = "a".repeat(40);
            let (a, index) = items(module, &hash, &commit, Distribution::Bundled).unwrap();
            let (b, other) = items(module, &hash, &commit, Distribution::Bundled).unwrap();
            assert_eq!(index, other);
            assert_eq!(a.len(), 48);
            let mut dictionary = 0;
            for (one, two) in a.iter().zip(&b) {
                assert_eq!(
                    frame(&one.manifest, module).unwrap(),
                    frame(&two.manifest, module).unwrap()
                );
                let manifest: Value = serde_json::from_slice(&one.manifest).unwrap();
                assert!(manifest["node"]["kind"] != "input.text");
                if manifest["node"]["kind"] == "text.dictionary-exact" {
                    dictionary += 1;
                    assert_eq!(
                        manifest["capabilities"],
                        json!([{"id":"dictionary.read","binding":"dictionary"}])
                    )
                } else {
                    assert_eq!(manifest["capabilities"], json!([]));
                }
            }
            assert_eq!(dictionary, 1);
            for (module, hash, commit) in [
                (b"bad".as_slice(), hash.clone(), commit.clone()),
                (module, "0".repeat(64), commit.clone()),
                (module, hash.clone(), "not-source".into()),
            ] {
                assert!(items(module, &hash, &commit, Distribution::Bundled).is_err());
            }
        }
        #[cfg(feature = "adopted-optional")]
        #[test]
        fn independent_packages_follow_the_ledger_and_ignore_the_source_commit() {
            let mut registry = Registry::new();
            diy_ime2_nodes::register_nodes(&mut registry).unwrap();
            diy_ime2_nodes::opt_in::register_adopted(&mut registry).unwrap();
            let mut kinds: BTreeSet<String> =
                registry.definitions().map(|d| d.kind.clone()).collect();
            kinds.extend(
                SERVICE_DEFINITIONS
                    .iter()
                    .map(|(kind, _)| (*kind).to_owned()),
            );
            assert_eq!(kinds.len(), 60);
            let modules: std::collections::BTreeMap<_, _> = kinds
                .iter()
                .map(|kind| {
                    let mut module = b" asm   ".to_vec();
                    module.extend_from_slice(kind.as_bytes());
                    (kind.clone(), module)
                })
                .collect();
            let ledger = |package: &dyn Fn(&str) -> Value, version: &dyn Fn(&str) -> String| {
                let releases: Vec<Value> = modules
                    .iter()
                    .map(|(kind, module)| {
                        json!({"kind":kind,"version":version(kind),"features":[],"moduleSha256":digest(module).unwrap(),"moduleBytes":module.len(),"packageSha256":package(kind),"packageBytes":null})
                    })
                    .collect();
                encode(&json!({"formatVersion":1,"releases":releases})).unwrap()
            };
            let draft = ledger(&|_| Value::Null, &|_| "0.2.0".into());
            let (first, index) = independent_items(&draft, &modules, &"a".repeat(40)).unwrap();
            let (second, other) = independent_items(&draft, &modules, &"b".repeat(40)).unwrap();
            assert_eq!(index["packages"], other["packages"]);
            assert_ne!(index["source"], other["source"]);
            assert_eq!(first.len(), 60);
            for ((one, module), (two, _)) in first.iter().zip(&second) {
                assert_eq!(one.manifest, two.manifest);
                let manifest: Value = serde_json::from_slice(&one.manifest).unwrap();
                assert_eq!(manifest["version"], "0.2.0");
                assert_eq!(manifest["moduleSha256"], digest(module).unwrap());
                assert_eq!(
                    manifest["capabilities"],
                    release_capabilities(manifest["node"]["kind"].as_str().unwrap())
                );
            }
            let zenzai = first
                .iter()
                .find(|(item, _)| item.file == "text.zenzai-convert.diynode")
                .unwrap();
            assert_eq!(zenzai.0.info["classification"], "service");
            assert_eq!(zenzai.0.info["nodeVersion"], 1);
            let hashes: std::collections::BTreeMap<String, String> = index["packages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| {
                    (
                        p["kind"].as_str().unwrap().into(),
                        p["sha256"].as_str().unwrap().into(),
                    )
                })
                .collect();
            let pinned = ledger(&|kind| json!(hashes[kind]), &|_| "0.2.0".into());
            assert!(independent_items(&pinned, &modules, &"c".repeat(40)).is_ok());
            // A version change without a ledger package update is refused.
            let moved = ledger(&|kind| json!(hashes[kind]), &|kind| {
                if kind == "text.stringify" {
                    "0.2.1".into()
                } else {
                    "0.2.0".into()
                }
            });
            assert!(independent_items(&moved, &modules, &"c".repeat(40)).is_err());
            // A changed module is refused until the ledger names it.
            let mut changed = modules.clone();
            changed.get_mut("text.stringify").unwrap().push(0);
            assert!(independent_items(&pinned, &changed, &"c".repeat(40)).is_err());
            let mut missing = modules.clone();
            missing.remove("text.stringify");
            assert!(independent_items(&draft, &missing, &"c".repeat(40)).is_err());
            assert!(independent_items(&draft, &modules, "not-source").is_err());
        }
        #[test]
        fn completed_directory_is_published_once_and_existing_files_are_preserved() {
            let parent = std::env::temp_dir().canonicalize().unwrap();
            let mut owner = Staged::new(&parent).unwrap();
            let output = owner.path.join("packages");
            let module = b"\0asm\x01\0\0\0";
            let hash = digest(module).unwrap();
            let commit = "b".repeat(40);
            let index = produce(module, &hash, &commit, &output, Distribution::Bundled).unwrap();
            let before = fs::read(output.join("official-index.json")).unwrap();
            assert!(produce(module, &hash, &commit, &output, Distribution::Bundled).is_err());
            assert_eq!(
                before,
                fs::read(output.join("official-index.json")).unwrap()
            );
            for package in index["packages"].as_array().unwrap() {
                let path = output.join(package["file"].as_str().unwrap());
                let bytes = fs::read(&path).unwrap();
                assert_eq!(digest(&bytes).unwrap(), package["sha256"]);
                assert_eq!(bytes.len() as u64, package["bytes"].as_u64().unwrap());
                fs::remove_file(&path).unwrap();
            }
            fs::remove_file(output.join("official-index.json")).unwrap();
            fs::remove_dir(output).unwrap();
            owner.files.clear();
        }
    }
}
#[cfg(windows)]
fn main() {
    if let Err(error) = producer::run() {
        eprintln!("official-packages: {error}");
        std::process::exit(1);
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("official-packages requires the supported Windows development environment");
    std::process::exit(1);
}
