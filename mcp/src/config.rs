use anyhow::Context;
use std::{net::SocketAddr, path::PathBuf};
use url::Url;

pub const DEFAULT_WIKI_HOST: &str = "wiki.flybase.org";

#[derive(Clone)]
pub struct Config {
    pub bind: SocketAddr,
    pub public_url: Url,
    pub release: String,
    pub chado_url: String,
    /// Release-matched regional data from the native CytoSearch site.
    pub cyto_catalog_dir: Option<PathBuf>,
    /// Offline FBbi and ChEBI term projection for this release, if configured.
    pub release_terms_path: Option<PathBuf>,
    /// Ranked representative references from released gene reports.
    pub representative_publications_path: Option<PathBuf>,
    /// Full-sample modENCODE expression bins for this release.
    pub expression_bins_path: Option<PathBuf>,
    /// Read-only published ontology membership index for this release.
    pub term_memberships_path: Option<PathBuf>,
    /// Offline FBim report projection for this release, if configured.
    pub release_images_path: Option<PathBuf>,
    /// Read-only website record cross-reference catalogs for this release, if configured.
    pub record_xrefs_dir: Option<PathBuf>,
    /// Read-only Citation Manager records for this FlyBase release.
    pub reference_ris_path: Option<PathBuf>,
    /// Read-only Interaction Browser network index for this release.
    pub interaction_network_path: Option<PathBuf>,
    /// Read-only index of Batch Download precomputed files for this release.
    pub precomputed_files_path: Option<PathBuf>,
    /// Read-only RNA region index and signal catalogs for this release.
    pub rnaseq_region_dir: Option<PathBuf>,
    /// Read-only Sequence Downloader records and chromosome blocks for the release.
    pub bulk_sequence_path: Option<PathBuf>,
    /// Read-only FlyBase/Alliance VEP report data.
    pub variant_consequences_path: Option<PathBuf>,
    /// Release-pinned JBrowse interval tracks.
    pub jbrowse_features_path: Option<PathBuf>,
    /// Release-matched expression tool patterns, owners and cited observations.
    pub expression_tools_path: Option<PathBuf>,
    /// Release-matched curated observations from compiled gene reports.
    pub curated_expression_path: Option<PathBuf>,
    /// Read-only release index used by the website's RNA-seq profile plots.
    pub quantitative_expression_path: Option<PathBuf>,
    /// Read-only release index for expression ribbons and developmental proteome.
    pub expression_widgets_path: Option<PathBuf>,
    /// Release-matched cell-type and microRNA expression atlas.
    pub expression_bargraphs_path: Option<PathBuf>,
    pub pool_size: usize,
    /// Read-only catalogue shared with the private BLAST worker.
    pub blast_catalogue_path: Option<PathBuf>,
    pub blast_base_url: Option<Url>,
    pub blast_token: Option<String>,
    /// Private wiki origin (`WIKI_BASE_URL`, `http://` only). Unset: the wiki tools answer `backend_unavailable`.
    pub wiki_base_url: Option<Url>,
    /// `Host` sent to the wiki origin (`WIKI_HOST_HEADER`, default `wiki.flybase.org`).
    pub wiki_host_header: String,
    /// Response cache bound in bytes (`FLYBASE_MCP_RESPONSE_CACHE_MB`, default 256 MiB; 0 disables it).
    pub response_cache_bytes: u64,
    /// Optional Sentry / GlitchTip DSN (`SENTRY_DSN`). Unset: error tracking disabled.
    pub sentry_dsn: Option<String>,
    /// Environment label for error tracking (`SENTRY_ENVIRONMENT`, default `production`).
    pub sentry_environment: String,
    /// Optional read-only capability discovery index directory (`FLYBASE_MCP_CAPABILITY_INDEX_DIR`).
    pub capability_index_dir: Option<PathBuf>,
    /// Optional path to `libonnxruntime.so` (`ORT_DYLIB_PATH`) for local capability embeddings.
    pub ort_dylib_path: Option<PathBuf>,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        let req = |k: &str| get(k).with_context(|| format!("missing required env var {k}"));
        Ok(Self {
            bind: req("FLYBASE_MCP_BIND")?
                .parse()
                .context("FLYBASE_MCP_BIND")?,
            public_url: req("FLYBASE_MCP_PUBLIC_URL")?
                .parse()
                .context("FLYBASE_MCP_PUBLIC_URL")?,
            release: req("FLYBASE_RELEASE")?,
            chado_url: req("CHADO_URL")?,
            cyto_catalog_dir: get("FLYBASE_MCP_CYTO_CATALOG_DIR")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            release_terms_path: get("FLYBASE_MCP_RELEASE_TERMS_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            representative_publications_path: get("FLYBASE_MCP_REPRESENTATIVE_PUBLICATIONS_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            expression_bins_path: get("FLYBASE_MCP_EXPRESSION_BINS_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            term_memberships_path: get("FLYBASE_MCP_TERM_MEMBERSHIPS_PATH")
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from),
            release_images_path: get("FLYBASE_MCP_RELEASE_IMAGES_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            record_xrefs_dir: get("FLYBASE_MCP_RECORD_XREFS_DIR")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            reference_ris_path: get("FLYBASE_MCP_REFERENCE_RIS_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            interaction_network_path: get("FLYBASE_MCP_INTERACTION_NETWORK_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            precomputed_files_path: get("FLYBASE_MCP_PRECOMPUTED_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            rnaseq_region_dir: get("FLYBASE_MCP_RNASEQ_REGION_DIR")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            bulk_sequence_path: get("FLYBASE_MCP_BULK_SEQUENCE_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            variant_consequences_path: get("FLYBASE_MCP_VARIANT_CONSEQUENCES_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            jbrowse_features_path: get("FLYBASE_MCP_JBROWSE_FEATURES_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            expression_tools_path: get("FLYBASE_MCP_EXPRESSION_TOOLS_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            curated_expression_path: get("FLYBASE_MCP_CURATED_EXPRESSION_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            quantitative_expression_path: get("FLYBASE_MCP_QUANTITATIVE_EXPRESSION_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            expression_bargraphs_path: get("FLYBASE_MCP_EXPRESSION_BARGRAPHS_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            expression_widgets_path: get("FLYBASE_MCP_EXPRESSION_WIDGETS_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            pool_size: get("CHADO_POOL_SIZE")
                .map(|v| v.parse())
                .transpose()
                .context("CHADO_POOL_SIZE")?
                .unwrap_or(32),
            blast_catalogue_path: get("FLYBASE_MCP_BLAST_CATALOGUE_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            blast_base_url: get("BLAST_BASE_URL")
                .map(|v| v.parse())
                .transpose()
                .context("BLAST_BASE_URL")?,
            blast_token: get("BLAST_SERVICE_TOKEN"),
            // An empty value (a compose file passing `${WIKI_BASE_URL:-}`) means unset.
            wiki_base_url: get("WIKI_BASE_URL")
                .filter(|v| !v.trim().is_empty())
                .map(|v| v.trim().parse())
                .transpose()
                .context("WIKI_BASE_URL")?,
            wiki_host_header: get("WIKI_HOST_HEADER")
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| DEFAULT_WIKI_HOST.into()),
            response_cache_bytes: get("FLYBASE_MCP_RESPONSE_CACHE_MB")
                .map(|v| v.parse::<u64>())
                .transpose()
                .context("FLYBASE_MCP_RESPONSE_CACHE_MB")?
                .unwrap_or(256)
                * 1024
                * 1024,
            sentry_dsn: get("SENTRY_DSN")
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty()),
            sentry_environment: get("SENTRY_ENVIRONMENT")
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "production".into()),
            capability_index_dir: get("FLYBASE_MCP_CAPABILITY_INDEX_DIR")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            ort_dylib_path: get("ORT_DYLIB_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
        })
    }

    /// Hostnames accepted by the Streamable HTTP host check. rmcp matches a bare hostname on any port.
    pub fn allowed_hosts(&self) -> Vec<String> {
        let host = self
            .public_url
            .host_str()
            .unwrap_or("localhost")
            .to_string();
        vec![host, "127.0.0.1".into(), "localhost".into()]
    }

    pub fn allowed_origins(&self) -> Vec<String> {
        vec![self.public_url.origin().ascii_serialization()]
    }
}

/// Replace the password in a connection URL with "***". Non-URL strings are hidden entirely.
fn redact_url(raw: &str) -> String {
    match Url::parse(raw) {
        Ok(mut u) => {
            if u.password().is_some() {
                let _ = u.set_password(Some("***"));
            }
            u.to_string()
        }
        Err(_) => "***".into(),
    }
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("bind", &self.bind)
            .field("public_url", &self.public_url)
            .field("release", &self.release)
            .field("chado_url", &redact_url(&self.chado_url))
            .field("cyto_catalog_dir", &self.cyto_catalog_dir)
            .field("release_terms_path", &self.release_terms_path)
            .field(
                "representative_publications_path",
                &self.representative_publications_path,
            )
            .field("expression_bins_path", &self.expression_bins_path)
            .field("term_memberships_path", &self.term_memberships_path)
            .field("release_images_path", &self.release_images_path)
            .field("record_xrefs_dir", &self.record_xrefs_dir)
            .field("reference_ris_path", &self.reference_ris_path)
            .field("interaction_network_path", &self.interaction_network_path)
            .field("precomputed_files_path", &self.precomputed_files_path)
            .field("rnaseq_region_dir", &self.rnaseq_region_dir)
            .field("bulk_sequence_path", &self.bulk_sequence_path)
            .field("variant_consequences_path", &self.variant_consequences_path)
            .field("jbrowse_features_path", &self.jbrowse_features_path)
            .field("expression_tools_path", &self.expression_tools_path)
            .field("curated_expression_path", &self.curated_expression_path)
            .field(
                "quantitative_expression_path",
                &self.quantitative_expression_path,
            )
            .field("expression_bargraphs_path", &self.expression_bargraphs_path)
            .field("expression_widgets_path", &self.expression_widgets_path)
            .field("pool_size", &self.pool_size)
            .field("blast_catalogue_path", &self.blast_catalogue_path)
            .field("blast_base_url", &self.blast_base_url)
            .field("blast_token", &self.blast_token.as_ref().map(|_| "***"))
            .field("wiki_base_url", &self.wiki_base_url)
            .field("wiki_host_header", &self.wiki_host_header)
            .field("response_cache_bytes", &self.response_cache_bytes)
            .field("sentry_dsn", &self.sentry_dsn.as_ref().map(|_| "***"))
            .field("sentry_environment", &self.sentry_environment)
            .field("capability_index_dir", &self.capability_index_dir)
            .field("ort_dylib_path", &self.ort_dylib_path)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn env(k: &str) -> Option<String> {
        match k {
            "FLYBASE_MCP_BIND" => Some("127.0.0.1:7200".into()),
            "FLYBASE_MCP_PUBLIC_URL" => Some("https://mcp.flybase.org".into()),
            "FLYBASE_RELEASE" => Some("FB2026_05".into()),
            "CHADO_URL" => Some("postgres://localhost:5432/flybase".into()),
            _ => None,
        }
    }
    #[test]
    fn defaults_and_hosts() {
        let c = Config::from_lookup(env).unwrap();
        assert_eq!(c.pool_size, 32);
        assert_eq!(c.response_cache_bytes, 256 * 1024 * 1024);
        assert!(c.allowed_hosts().contains(&"mcp.flybase.org".to_string()));
        assert_eq!(c.allowed_origins(), vec!["https://mcp.flybase.org"]);
        assert_eq!(c.wiki_base_url, None);
        assert_eq!(c.wiki_host_header, "wiki.flybase.org");
    }
    #[test]
    fn wiki_env_vars() {
        let c = Config::from_lookup(|k| match k {
            "WIKI_BASE_URL" => Some("http://192.0.2.10/".into()),
            "WIKI_HOST_HEADER" => Some("wiki.example.org".into()),
            _ => env(k),
        })
        .unwrap();
        assert_eq!(
            c.wiki_base_url.as_ref().map(|u| u.as_str()),
            Some("http://192.0.2.10/")
        );
        assert_eq!(c.wiki_host_header, "wiki.example.org");
        let d = format!("{c:?}");
        assert!(
            d.contains("wiki_base_url") && d.contains("192.0.2.10"),
            "{d}"
        );
        assert!(d.contains("wiki.example.org"), "{d}");
        let c = Config::from_lookup(|k| match k {
            "WIKI_BASE_URL" => Some(" ".into()),
            "WIKI_HOST_HEADER" => Some("".into()),
            _ => env(k),
        })
        .unwrap();
        assert_eq!(c.wiki_base_url, None, "an empty WIKI_BASE_URL is unset");
        assert_eq!(c.wiki_host_header, "wiki.flybase.org");
        let e = Config::from_lookup(|k| match k {
            "WIKI_BASE_URL" => Some("not a url".into()),
            _ => env(k),
        })
        .unwrap_err();
        assert!(e.to_string().contains("WIKI_BASE_URL"), "{e}");
    }
    #[test]
    fn debug_redacts_secrets() {
        // Built at runtime so no credential-shaped literal exists in source.
        let url = format!(
            "postgres://{}:{}@{}:5432/flybase",
            "alice", "hunter2", "db.example"
        );
        let expected = format!("postgres://{}:***@{}:5432/flybase", "alice", "db.example");
        let c = Config::from_lookup(|k| match k {
            "CHADO_URL" => Some(url.clone()),
            "BLAST_SERVICE_TOKEN" => Some("tok-secret".into()),
            "SENTRY_DSN" => Some("https://dsnkey998877@glitchtip.example/1".into()),
            _ => env(k),
        })
        .unwrap();
        let d = format!("{c:?}");
        assert!(!d.contains("hunter2"), "{d}");
        assert!(!d.contains("tok-secret"), "{d}");
        assert!(!d.contains("dsnkey998877"), "{d}");
        assert!(d.contains(&expected), "{d}");
        assert!(d.contains("FB2026_05"), "{d}");
    }
    #[test]
    fn missing_release_is_error() {
        let e = Config::from_lookup(|k| if k == "FLYBASE_RELEASE" { None } else { env(k) })
            .unwrap_err();
        assert!(e.to_string().contains("FLYBASE_RELEASE"));
    }
}
