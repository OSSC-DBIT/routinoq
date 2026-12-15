//! The Discord frontend: gateway (outbound WebSocket, GUILDS intent only), REST, slash commands
//! in one private channel, notifications as embeds.

pub mod gateway;
pub mod interaction;
pub mod render;
pub mod rest;
pub mod run;

/// View Channels (1 << 10) + Send Messages (1 << 11) + Embed Links (1 << 14) + Read Message
/// History (1 << 16).
pub const PERMISSIONS: u64 = (1 << 10) | (1 << 11) | (1 << 14) | (1 << 16);

/// The OAuth2 URL that adds the bot to the server (scopes bot + applications.commands).
pub fn invite_url(cfg: &crate::config::DiscordCfg) -> String {
    format!(
        "https://discord.com/oauth2/authorize?client_id={}&scope=bot%20applications.commands&permissions={PERMISSIONS}&guild_id={}&disable_guild_select=true",
        cfg.application_id, cfg.guild_id
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn invite() {
        assert_eq!(super::PERMISSIONS, 84_992);
        let c = crate::config::tests::sample().discord.unwrap();
        assert_eq!(
            super::invite_url(&c),
            "https://discord.com/oauth2/authorize?client_id=123456789012345678&scope=bot%20applications.commands&permissions=84992&guild_id=111111111111111111&disable_guild_select=true"
        );
    }
}
