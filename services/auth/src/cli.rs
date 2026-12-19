//! Command-line maintenance operations for the auth service.

use crate::domain::roles;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetRolesArgs {
    pub email: String,
    pub roles: Vec<String>,
}

/// Parses `--set-roles <email> <role>[,<role>...]`; `None` when the flag is absent.
pub fn parse_set_roles(
    args: impl IntoIterator<Item = String>,
) -> Option<Result<SetRolesArgs, String>> {
    let args: Vec<String> = args.into_iter().collect();
    if args.first().map(String::as_str) != Some("--set-roles") {
        return None;
    }
    if args.len() != 3 {
        return Some(Err(
            "usage: auth --set-roles <email> <role>[,<role>...]".to_owned()
        ));
    }
    let email = args[1].trim().to_owned();
    if email.is_empty() {
        return Some(Err("email must not be empty".to_owned()));
    }
    let raw = args[2].trim();
    let requested: Vec<String> = if raw.is_empty() {
        Vec::new()
    } else {
        raw.split(',')
            .map(|role| role.trim().to_owned())
            .filter(|role| !role.is_empty())
            .collect()
    };
    if !raw.is_empty() && requested.is_empty() {
        return Some(Err(
            "roles must be admin, reviewer, or an empty string to revoke all".to_owned(),
        ));
    }
    match roles::normalize(&requested) {
        Ok(roles) => Some(Ok(SetRolesArgs { email, roles })),
        Err(error) => {
            let detail = error
                .fields()
                .and_then(|fields| fields.get("roles"))
                .cloned()
                .unwrap_or_else(|| error.message().to_owned());
            Some(Err(detail))
        }
    }
}
