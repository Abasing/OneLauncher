use oneclient_net::RequestClient;
use reqwest::{Method, Request};
use serde::Deserialize;
use url::Url;

use crate::data::{JavaPackage, PackageArchive};
use crate::error::JavaResult;
use crate::platform::{HostArch, HostOs, HostTarget};
use crate::vendors::{JavaRuntimeProvider, JavaVendor};

/// Java 25 builds that still run on macOS 10.14 and 10.15, published by
/// Polyfrost at <https://github.com/Polyfrost/java-25-mojave>. Builds from the
/// other vendors need macOS 11 or newer for their graphics libraries, which is
/// why this provider only lists on those older systems and leaves the regular
/// vendors to serve every other major.
pub struct PolyfrostRuntimeProvider;

const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/Polyfrost/java-25-mojave/releases/latest";
const JAVA_MAJOR: u32 = 25;

#[derive(Deserialize)]
struct LatestRelease {
    tag_name: String,
    assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
}

#[async_trait::async_trait]
impl JavaRuntimeProvider for PolyfrostRuntimeProvider {
    fn vendor(&self) -> JavaVendor {
        JavaVendor::Polyfrost
    }

    async fn list_arch_packages(
        &self,
        major: Option<u32>,
        arch: HostArch,
        net: &RequestClient,
    ) -> JavaResult<Vec<JavaPackage>> {
        // The distribution targets the legacy x64 Macs; everywhere else the
        // regular vendors already ship builds that work.
        if HostTarget::CURRENT.os != HostOs::MacOs
            || arch != HostArch::X86_64
            || !crate::platform::is_legacy_macos()
            || major.is_some_and(|major| major != JAVA_MAJOR)
        {
            return Ok(Vec::new());
        }

        let release: LatestRelease = net
            .send_as(Request::new(Method::GET, Url::parse(LATEST_RELEASE_URL)?))
            .await?;

        // The repo also publishes an installer bundle; only the plain JDK zip
        // holds the layout the shared installer expects.
        let asset = release.assets.into_iter().find(|asset| {
            !asset.name.contains("installer")
                && asset.name.starts_with("polyfrost-jdk-")
                && asset.name.ends_with("-macos-x64.zip")
        });
        let Some(asset) = asset else {
            tracing::warn!("the java-25-mojave release carries no plain macos-x64 zip");
            return Ok(Vec::new());
        };

        Ok(vec![JavaPackage {
            download_url: asset.browser_download_url,
            name: format!(
                "polyfrost-java-{}-macos-x64",
                release.tag_name.replace('+', "-")
            ),
            java_version: vec![JAVA_MAJOR],
            vendor: JavaVendor::Polyfrost,
            archive: PackageArchive::Zip,
            checksum: None,
            size: None,
        }])
    }
}
