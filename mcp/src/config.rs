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
    /// Offline FBbi and ChEBI term projection for this release, if configured.
    pub release_terms_path: Option<PathBuf>,
    /// Offline FBim report projection for this release, if configured.
    pub release_images_path: Option<PathBuf>,
    /// Read-only website record cross-reference catalogs for this release, if configured.
    pub record_xrefs_dir: Option<PathBuf>,
    /// Read-only QueryBuilder field and dictionary index for this release.
    pub query_records_path: Option<PathBuf>,
    /// Read-only original QueryBuilder popup choices for this release.
    pub query_field_values_path: Option<PathBuf>,
    /// Read-only original QueryBuilder editor autocomplete index.
    pub query_field_autocomplete_path: Option<PathBuf>,
    /// Optional QueryBuilder expression statement sidecar for this release.
    pub query_expression_path: Option<PathBuf>,
    /// Read-only Citation Manager records for this FlyBase release.
    pub reference_ris_path: Option<PathBuf>,
    /// Read-only Interaction Browser network index for this release.
    pub interaction_network_path: Option<PathBuf>,
    /// Read-only index of Batch Download precomputed files for this release.
    pub precomputed_files_path: Option<PathBuf>,
    /// Read-only RNA region index and signal catalogs for this release.
    pub rnaseq_region_dir: Option<PathBuf>,
    /// Read-only website QuickSearch RNA-seq bin profiles for this release.
    pub rnaseq_profiles_path: Option<PathBuf>,
    /// Read-only Sequence Downloader records and chromosome blocks for the release.
    pub bulk_sequence_path: Option<PathBuf>,
    /// Release-matched curated observations from compiled gene reports.
    pub curated_expression_path: Option<PathBuf>,
    /// Read-only release index used by the website's RNA-seq profile plots.
    pub quantitative_expression_path: Option<PathBuf>,
    /// Read-only release index for expression ribbons and developmental proteome.
    pub expression_widgets_path: Option<PathBuf>,
    /// Release-matched dictionaries for QuickSearch field suggestions.
    pub quicksearch_suggestions_path: Option<PathBuf>,
    /// Release-matched cell-type and microRNA expression atlas.
    pub expression_bargraphs_path: Option<PathBuf>,
    pub pool_size: usize,
    pub blast_base_url: Option<Url>,
    pub blast_token: Option<String>,
    /// Private wiki origin (`WIKI_BASE_URL`, `http://` only). Unset: the wiki tools answer `backend_unavailable`.
    pub wiki_base_url: Option<Url>,
    /// `Host` sent to the wiki origin (`WIKI_HOST_HEADER`, default `wiki.flybase.org`).
    pub wiki_host_header: String,
    /// Response cache bound in bytes (`FLYBASE_MCP_RESPONSE_CACHE_MB`, default 256 MiB; 0 disables it).
    pub response_cache_bytes: u64,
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
            release_terms_path: get("FLYBASE_MCP_RELEASE_TERMS_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            release_images_path: get("FLYBASE_MCP_RELEASE_IMAGES_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            query_records_path: get("FLYBASE_MCP_QUERY_RECORDS_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            query_field_values_path: get("FLYBASE_MCP_QUERY_FIELD_VALUES_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            query_field_autocomplete_path: get("FLYBASE_MCP_QUERY_FIELD_AUTOCOMPLETE_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            query_expression_path: get("FLYBASE_MCP_QUERY_EXPRESSION_PATH")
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
            rnaseq_profiles_path: get("FLYBASE_MCP_RNASEQ_PROFILES_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            bulk_sequence_path: get("FLYBASE_MCP_BULK_SEQUENCE_PATH")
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
            quicksearch_suggestions_path: get("FLYBASE_MCP_QUICKSEARCH_SUGGESTIONS_PATH")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            pool_size: get("CHADO_POOL_SIZE")
                .map(|v| v.parse())
                .transpose()
                .context("CHADO_POOL_SIZE")?
                .unwrap_or(32),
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
            .field("release_terms_path", &self.release_terms_path)
            .field("release_images_path", &self.release_images_path)
            .field("record_xrefs_dir", &self.record_xrefs_dir)
            .field("query_records_path", &self.query_records_path)
            .field("query_field_values_path", &self.query_field_values_path)
            .field(
                "query_field_autocomplete_path",
                &self.query_field_autocomplete_path,
            )
            .field("query_expression_path", &self.query_expression_path)
            .field("reference_ris_path", &self.reference_ris_path)
            .field("interaction_network_path", &self.interaction_network_path)
            .field("precomputed_files_path", &self.precomputed_files_path)
            .field("rnaseq_region_dir", &self.rnaseq_region_dir)
            .field("rnaseq_profiles_path", &self.rnaseq_profiles_path)
            .field("bulk_sequence_path", &self.bulk_sequence_path)
            .field("curated_expression_path", &self.curated_expression_path)
            .field(
                "quantitative_expression_path",
                &self.quantitative_expression_path,
            )
            .field("expression_bargraphs_path", &self.expression_bargraphs_path)
            .field("expression_widgets_path", &self.expression_widgets_path)
            .field(
                "quicksearch_suggestions_path",
                &self.quicksearch_suggestions_path,
            )
            .field("pool_size", &self.pool_size)
            .field("blast_base_url", &self.blast_base_url)
            .field("blast_token", &self.blast_token.as_ref().map(|_| "***"))
            .field("wiki_base_url", &self.wiki_base_url)
            .field("wiki_host_header", &self.wiki_host_header)
            .field("response_cache_bytes", &self.response_cache_bytes)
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
            _ => env(k),
        })
        .unwrap();
        let d = format!("{c:?}");
        assert!(!d.contains("hunter2"), "{d}");
        assert!(!d.contains("tok-secret"), "{d}");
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
