use std::path::{Path, PathBuf};

use crate::LauncherResult;
use oneclient_common::domain::{ContentType, GameLoader};
use oneclient_common::paths;

use super::{
    ExistingFiles, ImportReport, ImportTarget, MigrationDetection, MigrationSource, SourceInstance,
};

const ROOT_INSTANCE_NAME: &str = paths::SHARED_MINECRAFT_DIR;

const IMPORT_EXCLUDE_TOP: &[&str] = &[
    "mods",
    "resourcepacks",
    "shaderpacks",
    "datapacks",
    "versions",
    "libraries",
    "assets",
    "bin",
    "jre",
    "logs",
    "crash-reports",
    "launcher_accounts.json",
    "launcher_accounts_microsoft_store.json",
    "launcher_msa_credentials.bin",
    "launcher_profiles.json",
    "launcher_settings.json",
    "usercache.json",
    "webcache",
    "webcache2",
    ".mojang",
    "cheatbreaker_accounts.json",
    "feather",
    "feather-mods",
    "feather-versions",
    "optionsLC.txt",
    "servers.dat_old",
    "cache",
    "downloads",
    "jfr",
    "skyblock-repo-cache",
    "meowdding-repo-cache",
];

pub fn old_root() -> Option<PathBuf> {
    let base = directories::BaseDirs::new().map(|d| {
        // Windows `%APPDATA%\.minecraft` (data_dir is Roaming)
        #[cfg(target_os = "windows")]
        {
            d.data_dir().join(".minecraft")
        }
        // macOS `~/Library/Application Support/minecraft` no leading dot
        #[cfg(target_os = "macos")]
        {
            d.data_dir().join("minecraft")
        }
        // Linux `~/.minecraft` not data_dir() (`~/.local/share`)
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            d.home_dir().join(".minecraft")
        }
    });

    let root = match std::env::var("VANILLA_MC_DIR") {
        Ok(dir) => PathBuf::from(dir),
        Err(_) => base?,
    };

    let exists = root.is_dir();
    tracing::debug!(root = %root.display(), exists, "vanilla migration: resolved old root");
    exists.then_some(root)
}

#[tracing::instrument]
pub async fn detect() -> LauncherResult<Option<MigrationDetection>> {
    let Some(root) = old_root() else {
        return Ok(None);
    };

    if !polyio::dir_has_content(&root).await {
        tracing::debug!(root = %root.display(), "vanilla migration: empty install, skipping");
        return Ok(None);
    }

    tracing::info!(root = %root.display(), "vanilla migration: detected install");

    Ok(Some(MigrationDetection {
        source: MigrationSource::Vanilla,
        instances: vec![SourceInstance {
            instance_id: 0,
            folder_name: ROOT_INSTANCE_NAME.to_string(),
            mc_version: String::new(),
            target_mc_version: None,
            mc_loader: GameLoader::Vanilla,
            target_mc_loader: None,
            categories: Vec::new(),
            has_game_dir: true,
        }],
        root,
    }))
}

#[tracing::instrument(skip(state, target))]
pub async fn import_game_dir(
    state: &std::sync::Arc<crate::LauncherState>,
    target: ImportTarget,
    existing: ExistingFiles,
) -> LauncherResult<ImportReport> {
    let Some(src) = old_root() else {
        return Ok(ImportReport::default());
    };

    let dest = super::target_dir(state, &target, existing).await?;
    existing.copy(&src, &dest, IMPORT_EXCLUDE_TOP).await
}

pub async fn pack_files(
    content_type: ContentType,
) -> LauncherResult<Option<(PathBuf, Vec<PathBuf>)>> {
    let Some(root) = old_root() else {
        return Ok(None);
    };
    let files = list_archives(&root, content_type).await?;
    Ok(Some((root.join(content_type.folder_name()), files)))
}

async fn list_archives(root: &Path, content_type: ContentType) -> LauncherResult<Vec<PathBuf>> {
    let folder = root.join(content_type.folder_name());
    if !folder.is_dir() {
        return Ok(Vec::new());
    }

    let mut entries = polyio::read_dir(&folder).await?;
    let mut files = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        let is_zip = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
        if is_zip && polyio::stat(&path).await.is_ok_and(|m| m.is_file()) {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let mut entries = tokio::fs::read_dir(&dir).await.unwrap();
            while let Some(entry) = entries.next_entry().await.unwrap() {
                let path = entry.path();
                let relative = path.strip_prefix(root).unwrap().to_path_buf();
                if entry.file_type().await.unwrap().is_dir() {
                    out.push((relative, Vec::new()));
                    stack.push(path);
                } else {
                    out.push((relative, tokio::fs::read(&path).await.unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    #[tokio::test]
    async fn pack_listing_reads_only_the_pack_folder_and_writes_nothing() {
        let root = polyio::tempdir().await.expect("root dir");
        let root = root.dir_path();

        for file in [
            "resourcepacks/Faithful 32x.zip",
            "resourcepacks/LOUD.ZIP",
            "resourcepacks/notes.txt",
            "resourcepacks/unzipped/pack.mcmeta",
            "resourcepacks/nested/inner.zip",
            "shaderpacks/BSL_v8.2.09.zip",
            "shaderpacks/BSL_v8.2.09.zip.txt",
            "mods/sodium.jar",
            "saves/world/level.dat",
            "options.txt",
        ] {
            let path = root.join(file);
            polyio::create_dir_all(path.parent().unwrap())
                .await
                .unwrap();
            polyio::write(path, file.as_bytes().to_vec()).await.unwrap();
        }
        let before = snapshot(root).await;

        let packs = list_archives(root, ContentType::ResourcePack)
            .await
            .unwrap();
        assert_eq!(
            packs,
            vec![
                root.join("resourcepacks/Faithful 32x.zip"),
                root.join("resourcepacks/LOUD.ZIP"),
            ]
        );

        let shaders = list_archives(root, ContentType::Shader).await.unwrap();
        assert_eq!(shaders, vec![root.join("shaderpacks/BSL_v8.2.09.zip")]);

        assert_eq!(snapshot(root).await, before);
    }

    #[tokio::test]
    async fn pack_listing_without_a_pack_folder_is_empty() {
        let root = polyio::tempdir().await.expect("root dir");
        let root = root.dir_path();

        assert!(
            list_archives(root, ContentType::ResourcePack)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(snapshot(root).await.is_empty());
    }

    #[tokio::test]
    async fn a_later_import_adds_only_what_is_missing() {
        let src = polyio::tempdir().await.expect("src dir");
        let dst = polyio::tempdir().await.expect("dst dir");
        let (src, dst) = (src.dir_path(), dst.dir_path());
        let write = |path: PathBuf, body: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        };
        for file in [
            "options.txt",
            "servers.dat",
            "saves/Old World/level.dat",
            "saves/Both/level.dat",
            "saves/Both/region/r.0.0.mca",
            "resourcepacks/faithful.zip",
            "screenshots/old.png",
            "mods/sodium.jar",
            "versions/1.21.1/1.21.1.jar",
            "launcher_accounts.json",
            "logs/latest.log",
        ] {
            write(src.join(file), "old");
        }
        for file in [
            "options.txt",
            "saves/Both/level.dat",
            "resourcepacks/mine.zip",
        ] {
            write(dst.join(file), "new");
        }

        let mut report = ExistingFiles::Keep
            .copy(src, dst, IMPORT_EXCLUDE_TOP)
            .await
            .unwrap();
        report.kept.sort();

        assert_eq!(report.kept, vec!["options.txt", "saves/Both"]);
        assert!(report.failed.is_empty());
        for (path, body) in [
            ("options.txt", "new"),
            ("servers.dat", "old"),
            ("saves/Old World/level.dat", "old"),
            ("saves/Both/level.dat", "new"),
            ("resourcepacks/mine.zip", "new"),
            ("screenshots/old.png", "old"),
        ] {
            assert_eq!(
                std::fs::read_to_string(dst.join(path)).unwrap(),
                body,
                "{path}"
            );
        }
        for skipped in [
            "saves/Both/region",
            "resourcepacks/faithful.zip",
            "mods",
            "versions",
            "launcher_accounts.json",
            "logs",
        ] {
            assert!(!dst.join(skipped).exists(), "{skipped} should not be there");
        }
    }

    #[tokio::test]
    async fn pack_listing_reads_only_the_pack_folder() {
        let root = polyio::tempdir().await.expect("root dir");
        let root = root.dir_path();

        for file in [
            "resourcepacks/Faithful 32x.zip",
            "resourcepacks/LOUD.ZIP",
            "resourcepacks/notes.txt",
            "resourcepacks/unzipped/pack.mcmeta",
            "resourcepacks/nested/inner.zip",
            "shaderpacks/BSL_v8.2.09.zip",
            "shaderpacks/BSL_v8.2.09.zip.txt",
            "mods/sodium.jar",
            "saves/world/level.dat",
            "options.txt",
        ] {
            let path = root.join(file);
            polyio::create_dir_all(path.parent().unwrap())
                .await
                .unwrap();
            polyio::write(path, file.as_bytes().to_vec()).await.unwrap();
        }

        let packs = list_archives(root, ContentType::ResourcePack)
            .await
            .unwrap();
        assert_eq!(
            packs,
            vec![
                root.join("resourcepacks/Faithful 32x.zip"),
                root.join("resourcepacks/LOUD.ZIP"),
            ]
        );

        let shaders = list_archives(root, ContentType::Shader).await.unwrap();
        assert_eq!(shaders, vec![root.join("shaderpacks/BSL_v8.2.09.zip")]);
    }

    #[tokio::test]
    async fn import_copies_user_data_and_skips_the_rest() {
        let src = polyio::tempdir().await.expect("src dir");
        let dst = polyio::tempdir().await.expect("dst dir");
        let (src, dst) = (src.dir_path(), dst.dir_path());

        for file in [
            "options.txt",
            "servers.dat",
            "launcher_accounts.json",
            "launcher_msa_credentials.bin",
            "cheatbreaker_accounts.json",
        ] {
            polyio::write(src.join(file), b"x".to_vec()).await.unwrap();
        }
        for (dir, file) in [
            ("saves", "world/level.dat"),
            ("config", "sodium.json"),
            ("screenshots", "shot.png"),
            ("mods", "sodium.jar"),
            ("resourcepacks", "faithful.zip"),
            ("shaderpacks", "bsl.zip"),
            ("datapacks", "pack.zip"),
            ("feather-mods", "mod.jar"),
            ("jre", "bin/java"),
            ("versions", "1.21.1/1.21.1.jar"),
            ("libraries", "com/foo/foo.jar"),
            ("assets", "objects/ab/abcdef"),
            ("logs", "latest.log"),
        ] {
            let path = src.join(dir).join(file);
            polyio::create_dir_all(path.parent().unwrap())
                .await
                .unwrap();
            polyio::write(path, b"x".to_vec()).await.unwrap();
        }

        polyio::copy_dir(src, dst, IMPORT_EXCLUDE_TOP)
            .await
            .unwrap();

        for kept in [
            "options.txt",
            "servers.dat",
            "saves/world/level.dat",
            "config/sodium.json",
            "screenshots/shot.png",
        ] {
            assert!(dst.join(kept).exists(), "{kept} should have been copied");
        }
        for skipped in [
            "mods",
            "resourcepacks",
            "shaderpacks",
            "datapacks",
            "versions",
            "libraries",
            "assets",
            "logs",
            "launcher_accounts.json",
            "launcher_msa_credentials.bin",
            "cheatbreaker_accounts.json",
            "feather-mods",
            "jre",
        ] {
            assert!(
                !dst.join(skipped).exists(),
                "{skipped} should not have been copied"
            );
        }
    }
}
