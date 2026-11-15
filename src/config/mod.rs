//! Load TOML config through one schema.
//!
//! The schema owns every supported default, value rule, help string, and
//! tradeoff note. The loader reads one selected file, validates each value
//! against that schema, and returns one immutable snapshot.
//!
//! Keep these invariants:
//!
//! - The schema is the only source of defaults.
//! - An invalid value falls back only that field.
//! - An unknown key produces a visible warning.
//! - A selected file that cannot be read or parsed fails startup.
//! - The snapshot contains no hidden setting outside the schema.

mod load;
mod model;
mod schema;

pub use load::{ConfigError, ConfigRequest, load};
pub use model::{
    BrowserConfig, Config, ConfigLoad, ConfigOrigin, ConfigSource, ConfigValue, ConfigWarning, InvalidChoice, Sort,
    SortDirection, SortMode,
};
pub use schema::{FieldSpec, ValueSpec, fields};
