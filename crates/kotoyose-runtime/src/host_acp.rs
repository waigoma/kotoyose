use crate::{RuntimeError, installer, isolation};
use kotoyose_domain::Surface;
use kotoyose_protocol::{ProviderDeclaration, bundled_declarations};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

pub(crate) fn resolve_command(
    provider: &str,
    offered: &[ProviderDeclaration],
    model: &str,
    surface: Surface,
    data_dir: Option<&Path>,
) -> Result<Vec<String>, RuntimeError> {
    let bundled = bundled_declarations();
    let rows: Vec<_> = offered.iter().chain(&bundled).collect();
    let env = |key: &str| std::env::var_os(key);
    let data_dir = data_dir
        .map(Path::to_path_buf)
        .or_else(|| env("HOME").map(|home| PathBuf::from(home).join(".local/share/kotoyose")));
    HostAcp {
        data_dir,
        env: &env,
    }
    .resolve(provider, &rows, model, surface)
}

struct HostAcp<'a> {
    data_dir: Option<PathBuf>,
    env: &'a dyn Fn(&str) -> Option<OsString>,
}

fn family(name: &str) -> &str {
    let name = name
        .strip_suffix("-cli")
        .or_else(|| name.strip_suffix("-build"))
        .unwrap_or(name);
    match name {
        "antigravity" => "agy",
        name => name,
    }
}

fn candidates(provider: &str) -> &[&str] {
    match family(provider) {
        "cursor" => &["agent", "cursor-agent"],
        "grok" => &["grok", "grok-cli", "grok-build"],
        "agy" => &["agy", "agy-cli", "antigravity", "antigravity-cli"],
        _ => &[],
    }
}

impl HostAcp<'_> {
    fn resolve(
        &self,
        provider: &str,
        rows: &[&ProviderDeclaration],
        model: &str,
        surface: Surface,
    ) -> Result<Vec<String>, RuntimeError> {
        let declaration = rows.iter().copied().find(|row| {
            [&row.id, &row.profile_id]
                .into_iter()
                .chain(&row.aliases)
                .any(|id| id == provider || family(id) == family(provider))
        });
        let args = if let Some(row) = declaration {
            let acp = row.acp.as_ref();
            acp.and_then(|acp| match surface {
                Surface::Read => acp.read_argv.as_ref(),
                Surface::Write => acp.write_argv.as_ref().or(acp.read_argv.as_ref()),
                Surface::Full => acp.unrestricted_argv.as_ref(),
            })
            .ok_or_else(|| {
                RuntimeError::ProviderError(format!(
                    "provider declaration has no ACP argv for surface {surface:?}"
                ))
            })?
            .iter()
            .map(|arg| arg.replace("{model}", model))
            .collect()
        } else {
            vec!["acp".into()]
        };
        let mut command = declaration
            .and_then(|row| self.declared_binary(row))
            .or_else(|| self.fallback(provider, declaration))
            .ok_or_else(|| {
                RuntimeError::ProviderError(format!(
                    "ACP executable not found for provider {provider:?}"
                ))
            })?;
        command.extend(args);
        Ok(command)
    }

    fn declared_binary(&self, row: &ProviderDeclaration) -> Option<Vec<String>> {
        let platform = installer::platform(row).ok()?;
        if let Some(path) = platform.official_installer.as_ref().and_then(|official| {
            official
                .binary_paths
                .iter()
                .filter_map(|template| self.expand_path(template))
                .find_map(|path| executable(&path))
        }) {
            return Some(vec![path.to_string_lossy().into_owned()]);
        }
        let data = self.data_dir.as_ref()?;
        for root in [
            data.join("tools/provider-data-v2"),
            data.join("tools/provider-data"),
            data.join("tools"),
        ] {
            if let Ok(command) = installer::managed_command(row, &root) {
                return Some(command);
            }
        }
        // 旧 Host Grok は installer の manifest を持たない tools/grok/<version>/grok 配置。
        if family(&row.id) == "grok" {
            let pin = platform.install.as_ref()?;
            let path = data.join("tools/grok").join(&pin.version).join(&pin.binary);
            return executable(&path).map(|path| vec![path.to_string_lossy().into_owned()]);
        }
        None
    }

    fn expand_path(&self, template: &str) -> Option<PathBuf> {
        let (prefix, suffix) = template.split_once('/')?;
        let key = prefix
            .strip_prefix('$')
            .or_else(|| prefix.strip_prefix('%')?.strip_suffix('%'))?;
        let root = (self.env)(key)?;
        let path = PathBuf::from(root).join(suffix);
        path.is_absolute().then_some(path)
    }

    fn fallback(
        &self,
        provider: &str,
        declaration: Option<&ProviderDeclaration>,
    ) -> Option<Vec<String>> {
        let paths = (self.env)("PATH").unwrap_or_default();
        let official = declaration
            .and_then(|row| installer::platform(row).ok())
            .and_then(|p| p.official_installer.as_ref());
        // Cursor の IDE launcher は CLI と同名ではないため候補に含めない。
        let names: Vec<_> = if family(provider) == "cursor" {
            candidates(provider).to_vec()
        } else {
            official
                .map(|o| o.binary_name.as_str())
                .into_iter()
                .chain(candidates(provider).iter().copied())
                .collect()
        };
        for name in names {
            if let Some(path) =
                std::env::split_paths(&paths).find_map(|dir| executable(&dir.join(name)))
            {
                return Some(vec![path.to_string_lossy().into_owned()]);
            }
        }
        if declaration.is_none() && family(provider) == "grok" {
            let mut paths: Vec<_> = std::fs::read_dir(self.data_dir.as_ref()?.join("tools/grok"))
                .ok()?
                .filter_map(Result::ok)
                .map(|e| e.path().join("grok"))
                .collect();
            paths.sort();
            return paths
                .into_iter()
                .find_map(|p| executable(&p))
                .map(|path| vec![path.to_string_lossy().into_owned()]);
        }
        None
    }
}

fn executable(path: &Path) -> Option<PathBuf> {
    path.to_str().and_then(isolation::find_executable)
}

#[cfg(test)]
#[path = "host_acp_tests.rs"]
mod tests;
