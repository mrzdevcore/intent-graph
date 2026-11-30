//! The schema a build reads from the tree's SQL, with its config.

use super::{build, tmp_with};
use ig_core::config::Config;

// `placeholders` fills a migration's `{name}`s from YAML config values, references resolved.
#[test]
fn sql_placeholders_take_config_values() {
    let dir = tmp_with(&[
        (
            "configs/tables.yml",
            "tables:\n  sales_schema: sales\n  orders: ${.catalog}.${.sales_schema}.orders\n",
        ),
        (
            "migrations/1.sql",
            "CREATE TABLE {catalog}.{sales_schema}.orders (id INT);\nALTER TABLE {orders} ADD c INT;\n",
        ),
    ]);
    let cfg = Config {
        placeholders: vec!["configs/*.yml".into()],
        ..Config::default()
    };
    let built = build(&dir, &cfg, None).unwrap();
    assert!(
        built.schema_notices.is_empty(),
        "{:?}",
        built.schema_notices
    );
    let t = &built.schema.tables[0];
    assert_eq!(t.name, "{catalog}.sales.orders");
    assert_eq!(t.columns.len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}
