//! Built-in `arduino-router` methods (router 0.11.0, `internal/msgpackrouter/router.go`, `main.go`).

/// Returns the router version string. Answered by the router itself; never reaches the MCU.
pub const VERSION: &str = "$/version";
/// `[name]`: route calls of `name` to this connection. Released automatically on disconnect.
pub const REGISTER: &str = "$/register";
/// `[name]`: stop routing `name` to this connection.
pub const UNREGISTER: &str = "$/unregister";
/// `[]`: drop every route this connection registered.
pub const RESET: &str = "$/reset";
/// `[bytes]`: cap outgoing message size for this connection (must be > 127).
pub const SET_MAX_MSG_SIZE: &str = "$/setMaxMsgSize";
