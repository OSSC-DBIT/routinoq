//! INTERACTION_CREATE: parsing, authorization and the reply bodies.
//!
//! Authorization, in this order (everything refused gets an ephemeral reply only the user sees):
//! 1. the interaction is from the configured guild and has a `member` (no DMs);
//! 2. the user is in `admin_user_ids` or has one of `core_role_ids` (from `member.roles`);
//! 3. it was used in the configured channel (core members are told which one);
//! 4. Admin commands need `admin_user_ids`.

use crate::commands::{Access, Spec};
use crate::config::{DiscordCfg, Snowflake};
use crate::secret::InteractionToken;
use serde::Deserialize;
use serde_json::{Value, json};

pub const APPLICATION_COMMAND: u8 = 2;
const EPHEMERAL: u64 = 1 << 6;

#[derive(Deserialize, Debug, Clone)]
pub struct User {
    pub id: Snowflake,
    #[serde(default)]
    pub username: String,
}

#[derive(Deserialize, Debug, Clone)]
pub struct Member {
    pub user: Option<User>,
    #[serde(default)]
    pub roles: Vec<Snowflake>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct Data {
    #[serde(default)]
    pub name: String,
}

/// The fields botd uses; everything else is ignored.
#[derive(Deserialize, Debug, Clone)]
pub struct Interaction {
    pub id: Snowflake,
    #[serde(rename = "type")]
    pub kind: u8,
    pub token: InteractionToken,
    pub guild_id: Option<Snowflake>,
    pub channel_id: Option<Snowflake>,
    pub member: Option<Member>,
    pub user: Option<User>,
    pub data: Option<Data>,
}

impl Interaction {
    pub fn parse(raw: &str) -> Result<Interaction, String> {
        // serde's message names the field, never the value
        serde_json::from_str(raw).map_err(|e| format!("bad interaction: {}", crate::report::clean(&e.to_string(), 100)))
    }

    pub fn command(&self) -> &str {
        self.data.as_ref().map(|d| d.name.as_str()).unwrap_or("")
    }

    pub fn user(&self) -> Option<&User> {
        self.member.as_ref().and_then(|m| m.user.as_ref()).or(self.user.as_ref())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deny {
    /// Not a member of the configured guild (or a DM).
    NotMember,
    /// No core role and not an admin.
    NotCore,
    /// Core member, wrong channel.
    WrongChannel,
    /// Admin command, not an admin.
    AdminOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow { admin: bool },
    Deny(Deny),
}

/// Authorize `i` for a command with `access` (None: an unknown command, needs Core).
pub fn authorize(i: &Interaction, cfg: &DiscordCfg, access: Access) -> Decision {
    let Some(member) = &i.member else { return Decision::Deny(Deny::NotMember) };
    if i.guild_id != Some(cfg.guild_id) {
        return Decision::Deny(Deny::NotMember);
    }
    let Some(user) = &member.user else { return Decision::Deny(Deny::NotMember) };
    let admin = cfg.admin_user_ids.contains(&user.id);
    let core = admin || member.roles.iter().any(|r| cfg.core_role_ids.contains(r));
    if !core {
        return Decision::Deny(Deny::NotCore);
    }
    if i.channel_id != Some(cfg.channel_id) {
        return Decision::Deny(Deny::WrongChannel);
    }
    if access == Access::Admin && !admin {
        return Decision::Deny(Deny::AdminOnly);
    }
    Decision::Allow { admin }
}

pub fn deny_text(d: Deny, cfg: &DiscordCfg) -> String {
    match d {
        Deny::NotMember | Deny::NotCore => "Sorry, you are not allowed to use this bot.".into(),
        Deny::WrongChannel => format!("Please use the bot in <#{}>.", cfg.channel_id),
        Deny::AdminOnly => "This command is for the router admins only.".into(),
    }
}

/// Type 4 with flags EPHEMERAL: only the user sees it.
pub fn ephemeral(text: &str) -> Value {
    json!({"type": 4, "data": {"content": text, "flags": EPHEMERAL, "allowed_mentions": {"parse": []}}})
}

/// Type 4: a public reply with the message body (embeds).
pub fn reply(message: Value) -> Value {
    json!({"type": 4, "data": message})
}

/// Type 5: "botd is thinking…"; the content follows with PATCH @original.
pub fn deferred() -> Value {
    json!({"type": 5})
}

/// The command list for PUT /applications/{app}/guilds/{guild}/commands.
pub fn registration(commands: &[Spec]) -> Value {
    Value::Array(
        commands
            .iter()
            .map(|c| {
                // a guild command: no `contexts` / `integration_types` (global commands only)
                json!({"name": c.name, "type": 1, "description": c.description})
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::COMMANDS;
    use crate::config::tests::{ADMIN, CHANNEL, CORE_ROLE, GUILD, sample};

    pub fn raw(guild: u64, channel: u64, user: u64, roles: &[u64], cmd: &str) -> String {
        let roles: Vec<String> = roles.iter().map(|r| format!("\"{r}\"")).collect();
        format!(
            r#"{{"id":"1300000000000000001","application_id":"123456789012345678","type":2,"token":"aW50ZXJhY3Rpb246MTIz.tok-en_x",
               "guild_id":"{guild}","channel_id":"{channel}","locale":"en-GB","version":1,"app_permissions":"84992",
               "member":{{"user":{{"id":"{user}","username":"ravi","global_name":"Ravi"}},"roles":[{}],"permissions":"0"}},
               "data":{{"id":"99","name":"{cmd}","type":1}}}}"#,
            roles.join(",")
        )
    }

    fn decide(raw: &str, access: Access) -> Decision {
        let cfg = sample().discord.unwrap();
        authorize(&Interaction::parse(raw).unwrap(), &cfg, access)
    }

    const MEMBER: u64 = 555_555_555_555_555_555;
    const OTHER: u64 = 666_666_666_666_666_666;

    #[test]
    fn parse_interaction() {
        let i = Interaction::parse(&raw(GUILD, CHANNEL, MEMBER, &[CORE_ROLE], "status")).unwrap();
        assert_eq!(i.kind, APPLICATION_COMMAND);
        assert_eq!(i.id, Snowflake(1_300_000_000_000_000_001));
        assert_eq!(i.command(), "status");
        assert_eq!(i.user().unwrap().username, "ravi");
        assert_eq!(i.member.as_ref().unwrap().roles, vec![Snowflake(CORE_ROLE)]);
        assert!(!format!("{i:?}").contains("tok-en_x"), "Debug hides the interaction token");
        // any printable token is accepted (and percent-encoded in the path); control characters are not
        let odd = raw(GUILD, CHANNEL, MEMBER, &[], "status").replace("aW50ZXJhY3Rpb246MTIz.tok-en_x", "ab+c/d=");
        assert_eq!(Interaction::parse(&odd).unwrap().token.path_segment(), "ab%2Bc%2Fd%3D");
        let bad = raw(GUILD, CHANNEL, MEMBER, &[], "status").replace("aW50ZXJhY3Rpb246MTIz.tok-en_x", "secret\\u0001x");
        let e = Interaction::parse(&bad).unwrap_err();
        assert!(!e.contains("secret"), "{e}");
        assert!(Interaction::parse("{}").is_err());
    }

    #[test]
    fn authorization_matrix() {
        use Decision::{Allow, Deny as No};
        use super::Deny::*;
        assert_eq!(decide(&raw(GUILD, CHANNEL, MEMBER, &[CORE_ROLE], "status"), Access::Core), Allow { admin: false });
        assert_eq!(decide(&raw(GUILD, CHANNEL, MEMBER, &[OTHER, CORE_ROLE], "status"), Access::Core), Allow { admin: false });
        assert_eq!(decide(&raw(GUILD, CHANNEL, MEMBER, &[OTHER], "status"), Access::Core), No(NotCore));
        assert_eq!(decide(&raw(GUILD, CHANNEL, MEMBER, &[], "status"), Access::Core), No(NotCore));
        // @everyone's id is the guild id; it is never a core role
        assert_eq!(decide(&raw(GUILD, CHANNEL, MEMBER, &[GUILD], "status"), Access::Core), No(NotCore));
        assert_eq!(decide(&raw(GUILD, OTHER, MEMBER, &[CORE_ROLE], "status"), Access::Core), No(WrongChannel));
        assert_eq!(decide(&raw(GUILD, OTHER, MEMBER, &[], "status"), Access::Core), No(NotCore), "non-members learn nothing about the channel");
        assert_eq!(decide(&raw(OTHER, CHANNEL, MEMBER, &[CORE_ROLE], "status"), Access::Core), No(NotMember));
        // admins: no role needed, admin commands allowed
        assert_eq!(decide(&raw(GUILD, CHANNEL, ADMIN, &[], "status"), Access::Core), Allow { admin: true });
        assert_eq!(decide(&raw(GUILD, CHANNEL, ADMIN, &[], "bot"), Access::Admin), Allow { admin: true });
        assert_eq!(decide(&raw(GUILD, CHANNEL, MEMBER, &[CORE_ROLE], "bot"), Access::Admin), No(AdminOnly));
        assert_eq!(decide(&raw(GUILD, OTHER, ADMIN, &[], "bot"), Access::Admin), No(WrongChannel));
        // a DM (no member, a top-level user)
        let dm = format!(
            r#"{{"id":"1","type":2,"token":"t","channel_id":"{CHANNEL}","user":{{"id":"{ADMIN}","username":"p"}},"data":{{"name":"status"}}}}"#
        );
        assert_eq!(decide(&dm, Access::Core), No(NotMember));
    }

    #[test]
    fn reply_bodies() {
        let cfg = sample().discord.unwrap();
        let e = ephemeral(&deny_text(Deny::WrongChannel, &cfg));
        assert_eq!(e["type"], 4);
        assert_eq!(e["data"]["flags"], 64);
        assert_eq!(e["data"]["content"], format!("Please use the bot in <#{CHANNEL}>."));
        assert_eq!(e["data"]["allowed_mentions"], json!({"parse": []}));
        assert_eq!(deny_text(Deny::NotCore, &cfg), "Sorry, you are not allowed to use this bot.");
        assert_eq!(deferred(), json!({"type": 5}));
        assert_eq!(reply(json!({"embeds": []}))["type"], 4);
        let reg = registration(&COMMANDS);
        assert_eq!(reg.as_array().unwrap().len(), COMMANDS.len());
        assert_eq!(reg[0], json!({"name": "status", "type": 1, "description": COMMANDS[0].description}));
    }
}
