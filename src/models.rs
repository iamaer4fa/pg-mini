use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TlsMode {
    #[default]
    Disable,
    Prefer,
    Require,
}

impl TlsMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Disable => "Disable",
            Self::Prefer => "Prefer TLS (allow plaintext fallback)",
            Self::Require => "Require verified TLS",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConnectionConfig {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub tls_mode: TlsMode,
    #[serde(default)]
    pub tls_root_cert: String,
    #[serde(default = "default_statement_timeout_seconds")]
    pub statement_timeout_seconds: u32,
    #[serde(default = "default_lock_timeout_seconds")]
    pub lock_timeout_seconds: u32,
}

fn default_statement_timeout_seconds() -> u32 {
    60
}

fn default_lock_timeout_seconds() -> u32 {
    5
}

impl Default for ConnectionConfig {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: "Local PostgreSQL".to_string(),
            host: "localhost".to_string(),
            port: 5432,
            database: "postgres".to_string(),
            username: "postgres".to_string(),
            password: String::new(),
            tls_mode: TlsMode::Disable,
            tls_root_cert: String::new(),
            statement_timeout_seconds: default_statement_timeout_seconds(),
            lock_timeout_seconds: default_lock_timeout_seconds(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DatabaseItem {
    pub name: String,
    pub size: Option<String>,
    pub is_current: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CellValue {
    pub text: String,
    pub is_null: bool,
    pub is_number: bool,
}

#[derive(Debug, Clone)]
pub struct EditableCell {
    pub text: String,
    pub is_null: bool,
    pub use_default: bool,
}

impl EditableCell {
    pub fn from_cell(cell: &CellValue) -> Self {
        Self {
            text: cell.text.clone(),
            is_null: cell.is_null,
            use_default: false,
        }
    }
}

impl CellValue {
    pub fn new_null() -> Self {
        Self {
            text: "NULL".to_string(),
            is_null: true,
            is_number: false,
        }
    }

    pub fn new_text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_null: false,
            is_number: false,
        }
    }

    pub fn new_number(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_null: false,
            is_number: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct QueryResult {
    pub query: String,
    pub columns: Vec<String>,
    pub column_types: Vec<String>,
    pub rows: Vec<Vec<CellValue>>,
    pub rows_affected: Option<u64>,
    pub execution_time_ms: f64,
    pub is_select: bool,
    pub has_more_rows: bool,
}

#[derive(Debug, Clone)]
pub struct RestoreArchiveEntry {
    pub line: String,
}

#[derive(Debug, Clone)]
pub struct BackupRestorePreflight {
    pub tool: String,
    pub tool_version: String,
    pub server_version: String,
    pub target_database: String,
    pub format: String,
    pub command_preview: String,
    pub database_size_bytes: Option<u64>,
    pub available_space_bytes: Option<u64>,
    pub restore_entries: Arc<Vec<RestoreArchiveEntry>>,
    pub warnings: Vec<String>,
}

impl QueryResult {
    pub fn empty() -> Self {
        Self {
            query: String::new(),
            columns: Vec::new(),
            column_types: Vec::new(),
            rows: Vec::new(),
            rows_affected: None,
            execution_time_ms: 0.0,
            is_select: true,
            has_more_rows: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableItem {
    pub schema: String,
    pub name: String,
    pub table_type: String, // "BASE TABLE", "VIEW", "FOREIGN TABLE"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DbObjectKind {
    Database,
    Schema,
    Table,
    View,
    MaterializedView,
    Sequence,
    Function,
    Procedure,
    Type,
    Extension,
}

impl DbObjectKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Database => "Databases",
            Self::Schema => "Schemas",
            Self::Table => "Tables",
            Self::View => "Views",
            Self::MaterializedView => "Materialized Views",
            Self::Sequence => "Sequences",
            Self::Function => "Functions",
            Self::Procedure => "Procedures",
            Self::Type => "Types",
            Self::Extension => "Extensions",
        }
    }

    pub fn singular(self) -> &'static str {
        match self {
            Self::Database => "Database",
            Self::Schema => "Schema",
            Self::Table => "Table",
            Self::View => "View",
            Self::MaterializedView => "Materialized View",
            Self::Sequence => "Sequence",
            Self::Function => "Function",
            Self::Procedure => "Procedure",
            Self::Type => "Type",
            Self::Extension => "Extension",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Database => "🗄️",
            Self::Schema => "📁",
            Self::Table => "📄",
            Self::View => "👁",
            Self::MaterializedView => "🧱",
            Self::Sequence => "🔢",
            Self::Function => "ƒ",
            Self::Procedure => "⚙",
            Self::Type => "🔤",
            Self::Extension => "🧩",
        }
    }

    pub fn create_sql(self, schema: Option<&str>, name: &str) -> String {
        let qualified = qualified_name(schema, name);
        match self {
            Self::Database => format!("CREATE DATABASE {};", quote_ident(name)),
            Self::Schema => format!("CREATE SCHEMA {};", quote_ident(name)),
            Self::Table => format!(
                "CREATE TABLE {} (id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY);",
                qualified
            ),
            Self::View => format!("CREATE VIEW {} AS\nSELECT 1 AS id;", qualified),
            Self::MaterializedView => {
                format!("CREATE MATERIALIZED VIEW {} AS\nSELECT 1 AS id;", qualified)
            }
            Self::Sequence => format!("CREATE SEQUENCE {};", qualified),
            Self::Function => format!(
                "CREATE FUNCTION {}() RETURNS void\nLANGUAGE plpgsql AS $$\nBEGIN\n    RETURN;\nEND;\n$$;",
                qualified
            ),
            Self::Procedure => format!(
                "CREATE PROCEDURE {}()\nLANGUAGE plpgsql AS $$\nBEGIN\n    NULL;\nEND;\n$$;",
                qualified
            ),
            Self::Type => format!("CREATE TYPE {} AS ENUM ('value');", qualified),
            Self::Extension => format!("CREATE EXTENSION {};", quote_ident(name)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ObjectTreeKey {
    pub schema: Option<String>,
    pub kind: DbObjectKind,
}

#[derive(Debug, Clone)]
pub struct DbObjectItem {
    pub name: String,
    pub identity_arguments: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DbObjectRef {
    pub kind: DbObjectKind,
    pub schema: Option<String>,
    pub name: String,
    pub identity_arguments: Option<String>,
}

impl DbObjectRef {
    pub fn qualified_name(&self) -> String {
        let mut name = qualified_name(self.schema.as_deref(), &self.name);
        if matches!(self.kind, DbObjectKind::Function | DbObjectKind::Procedure) {
            name.push('(');
            name.push_str(self.identity_arguments.as_deref().unwrap_or(""));
            name.push(')');
        }
        name
    }

    pub fn drop_sql(&self) -> String {
        let command = match self.kind {
            DbObjectKind::Database => "DATABASE",
            DbObjectKind::Schema => "SCHEMA",
            DbObjectKind::Table => "TABLE",
            DbObjectKind::View => "VIEW",
            DbObjectKind::MaterializedView => "MATERIALIZED VIEW",
            DbObjectKind::Sequence => "SEQUENCE",
            DbObjectKind::Function => "FUNCTION",
            DbObjectKind::Procedure => "PROCEDURE",
            DbObjectKind::Type => "TYPE",
            DbObjectKind::Extension => "EXTENSION",
        };
        format!("DROP {command} {};", self.qualified_name())
    }

    pub fn rename_sql(&self, new_name: &str) -> Option<String> {
        let command = match self.kind {
            DbObjectKind::Database => "DATABASE",
            DbObjectKind::Schema => "SCHEMA",
            DbObjectKind::Table => "TABLE",
            DbObjectKind::View => "VIEW",
            DbObjectKind::MaterializedView => "MATERIALIZED VIEW",
            DbObjectKind::Sequence => "SEQUENCE",
            DbObjectKind::Function => "FUNCTION",
            DbObjectKind::Procedure => "PROCEDURE",
            DbObjectKind::Type => "TYPE",
            DbObjectKind::Extension => return None,
        };
        let target = if matches!(self.kind, DbObjectKind::Database | DbObjectKind::Schema) {
            quote_ident(&self.name)
        } else {
            self.qualified_name()
        };
        Some(format!(
            "ALTER {command} {target} RENAME TO {};",
            quote_ident(new_name)
        ))
    }

    pub fn properties_sql(&self) -> String {
        match self.kind {
            DbObjectKind::Database => format!(
                "SELECT datname AS database_name, pg_catalog.pg_get_userbyid(datdba) AS owner,\n\
                 pg_catalog.pg_size_pretty(pg_catalog.pg_database_size(datname)) AS size\n\
                 FROM pg_catalog.pg_database WHERE datname = {};",
                quote_literal(&self.name)
            ),
            DbObjectKind::Schema => format!(
                "SELECT n.nspname AS schema_name, pg_get_userbyid(n.nspowner) AS owner\n\
                 FROM pg_catalog.pg_namespace AS n WHERE n.nspname = {};",
                quote_literal(self.name.as_str())
            ),
            DbObjectKind::Table | DbObjectKind::View | DbObjectKind::MaterializedView => format!(
                "SELECT a.attname AS column_name, pg_catalog.format_type(a.atttypid, a.atttypmod) AS data_type,\n\
                 a.attnotnull AS not_null, pg_catalog.pg_get_expr(d.adbin, d.adrelid) AS default_value\n\
                 FROM pg_catalog.pg_attribute AS a\n\
                 JOIN pg_catalog.pg_class AS c ON c.oid = a.attrelid\n\
                 JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace\n\
                 LEFT JOIN pg_catalog.pg_attrdef AS d ON d.adrelid = c.oid AND d.adnum = a.attnum\n\
                 WHERE n.nspname = {} AND c.relname = {} AND a.attnum > 0 AND NOT a.attisdropped\n\
                 ORDER BY a.attnum;",
                quote_literal(self.schema.as_deref().unwrap_or("")),
                quote_literal(&self.name)
            ),
            DbObjectKind::Function | DbObjectKind::Procedure => format!(
                "SELECT pg_catalog.pg_get_functiondef({}::pg_catalog.regprocedure) AS definition;",
                quote_literal(&self.qualified_name())
            ),
            DbObjectKind::Sequence => format!("SELECT * FROM {};", self.qualified_name()),
            DbObjectKind::Type => format!(
                "SELECT t.typname AS type_name, t.typtype AS type_kind, pg_catalog.format_type(t.typbasetype, t.typtypmod) AS base_type\n\
                 FROM pg_catalog.pg_type AS t JOIN pg_catalog.pg_namespace AS n ON n.oid = t.typnamespace\n\
                 WHERE n.nspname = {} AND t.typname = {};",
                quote_literal(self.schema.as_deref().unwrap_or("")),
                quote_literal(&self.name)
            ),
            DbObjectKind::Extension => format!(
                "SELECT e.extname, e.extversion, n.nspname AS schema_name\n\
                 FROM pg_catalog.pg_extension AS e JOIN pg_catalog.pg_namespace AS n ON n.oid = e.extnamespace\n\
                 WHERE e.extname = {};",
                quote_literal(&self.name)
            ),
        }
    }

    pub fn generate_sql_query(&self) -> String {
        match self.kind {
            DbObjectKind::Database => format!(
                "SELECT format('CREATE DATABASE %I WITH OWNER = %I ENCODING = %L LC_COLLATE = %L LC_CTYPE = %L TEMPLATE = template0;',\n\
                 d.datname, pg_catalog.pg_get_userbyid(d.datdba), pg_catalog.pg_encoding_to_char(d.encoding),\n\
                 d.datcollate, d.datctype) AS create_sql\n\
                 FROM pg_catalog.pg_database AS d WHERE d.datname = {};",
                quote_literal(&self.name)
            ),
            DbObjectKind::Schema => format!(
                "SELECT format('CREATE SCHEMA %I AUTHORIZATION %I;', n.nspname,\n\
                 pg_catalog.pg_get_userbyid(n.nspowner)) AS create_sql\n\
                 FROM pg_catalog.pg_namespace AS n WHERE n.nspname = {};",
                quote_literal(&self.name)
            ),
            DbObjectKind::Table => {
                let schema = quote_literal(self.schema.as_deref().unwrap_or(""));
                let table = quote_literal(&self.name);
                format!(
                    "SELECT format('CREATE TABLE %I.%I (%s%s);', n.nspname, c.relname,\n\
                     string_agg(format('%I %s%s%s%s', a.attname,\n\
                     pg_catalog.format_type(a.atttypid, a.atttypmod),\n\
                     CASE a.attidentity WHEN 'a' THEN ' GENERATED ALWAYS AS IDENTITY' WHEN 'd' THEN ' GENERATED BY DEFAULT AS IDENTITY' ELSE '' END,\n\
                     CASE WHEN a.attnotnull THEN ' NOT NULL' ELSE '' END,\n\
                     CASE WHEN d.adbin IS NULL THEN '' ELSE ' DEFAULT ' || pg_catalog.pg_get_expr(d.adbin, d.adrelid) END), ', ' ORDER BY a.attnum),\n\
                     COALESCE((SELECT ', ' || string_agg(pg_catalog.pg_get_constraintdef(con.oid, true), ', ' ORDER BY con.conname)\n\
                       FROM pg_catalog.pg_constraint AS con WHERE con.conrelid = c.oid), '')) AS create_sql\n\
                     FROM pg_catalog.pg_class AS c\n\
                     JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace\n\
                     JOIN pg_catalog.pg_attribute AS a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped\n\
                     LEFT JOIN pg_catalog.pg_attrdef AS d ON d.adrelid = c.oid AND d.adnum = a.attnum\n\
                     WHERE n.nspname = {schema} AND c.relname = {table}\n\
                     GROUP BY n.nspname, c.relname, c.oid;",
                    schema = schema,
                    table = table,
                )
            }
            DbObjectKind::View | DbObjectKind::MaterializedView => format!(
                "SELECT 'CREATE {} ' || pg_catalog.quote_ident(n.nspname) || '.' || pg_catalog.quote_ident(c.relname) ||\n\
                 ' AS ' || pg_catalog.pg_get_viewdef(c.oid, true) || ';' AS create_sql\n\
                 FROM pg_catalog.pg_class AS c JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace\n\
                 WHERE n.nspname = {} AND c.relname = {};",
                if self.kind == DbObjectKind::View {
                    "VIEW"
                } else {
                    "MATERIALIZED VIEW"
                },
                quote_literal(self.schema.as_deref().unwrap_or("")),
                quote_literal(&self.name)
            ),
            DbObjectKind::Function | DbObjectKind::Procedure => self.properties_sql(),
            DbObjectKind::Sequence => format!(
                "SELECT format('CREATE SEQUENCE %I.%I AS %s INCREMENT BY %s MINVALUE %s MAXVALUE %s START WITH %s CACHE %s%s;',\n\
                 n.nspname, c.relname, pg_catalog.format_type(s.seqtypid, NULL), s.seqincrement,\n\
                 s.seqmin, s.seqmax, s.seqstart, s.seqcache,\n\
                 CASE WHEN s.seqcycle THEN ' CYCLE' ELSE ' NO CYCLE' END) AS create_sql\n\
                 FROM pg_catalog.pg_sequence AS s\n\
                 JOIN pg_catalog.pg_class AS c ON c.oid = s.seqrelid\n\
                 JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace\n\
                 WHERE n.nspname = {} AND c.relname = {};",
                quote_literal(self.schema.as_deref().unwrap_or("")),
                quote_literal(&self.name)
            ),
            DbObjectKind::Type => format!(
                "SELECT CASE\n\
                 WHEN t.typtype = 'e' THEN format('CREATE TYPE %I.%I AS ENUM (%s);', n.nspname, t.typname,\n\
                   (SELECT string_agg(pg_catalog.quote_literal(e.enumlabel), ', ' ORDER BY e.enumsortorder)\n\
                    FROM pg_catalog.pg_enum AS e WHERE e.enumtypid = t.oid))\n\
                 WHEN t.typtype = 'd' THEN format('CREATE DOMAIN %I.%I AS %s%s;', n.nspname, t.typname,\n\
                   pg_catalog.format_type(t.typbasetype, t.typtypmod),\n\
                   CASE WHEN t.typnotnull THEN ' NOT NULL' ELSE '' END)\n\
                 ELSE format('-- DDL for type %I.%I requires additional type-specific options.', n.nspname, t.typname)\n\
                 END AS create_sql\n\
                 FROM pg_catalog.pg_type AS t\n\
                 JOIN pg_catalog.pg_namespace AS n ON n.oid = t.typnamespace\n\
                 WHERE n.nspname = {} AND t.typname = {};",
                quote_literal(self.schema.as_deref().unwrap_or("")),
                quote_literal(&self.name)
            ),
            DbObjectKind::Extension => format!(
                "SELECT format('CREATE EXTENSION %I WITH SCHEMA %I VERSION %L;',\n\
                 e.extname, n.nspname, e.extversion) AS create_sql\n\
                 FROM pg_catalog.pg_extension AS e\n\
                 JOIN pg_catalog.pg_namespace AS n ON n.oid = e.extnamespace\n\
                 WHERE e.extname = {};",
                quote_literal(&self.name)
            ),
        }
    }
}

fn qualified_name(schema: Option<&str>, name: &str) -> String {
    match schema {
        Some(schema) => format!("{}.{}", quote_ident(schema), quote_ident(name)),
        None => quote_ident(name),
    }
}

fn quote_ident(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn quote_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[derive(Debug, Clone)]
pub struct ColumnItem {
    pub name: String,
    pub data_type: String,
    pub is_nullable: bool,
    pub default_value: Option<String>,
    pub is_primary_key: bool,
}

#[derive(Debug, Clone)]
pub struct AddColumnForm {
    pub schema: String,
    pub table: String,
    pub column_name: String,
    pub data_type: String,
    pub is_nullable: bool,
    pub default_value: String,
    pub is_primary_key: bool,
}

impl AddColumnForm {
    pub fn new(schema: impl Into<String>, table: impl Into<String>) -> Self {
        Self {
            schema: schema.into(),
            table: table.into(),
            column_name: String::new(),
            data_type: "VARCHAR(255)".to_string(),
            is_nullable: true,
            default_value: String::new(),
            is_primary_key: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CreateTableForm {
    pub schema: String,
    pub table_name: String,
    pub add_id_pk: bool,
}

impl CreateTableForm {
    pub fn new(schema: impl Into<String>) -> Self {
        Self {
            schema: schema.into(),
            table_name: String::new(),
            add_id_pk: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoleItem {
    pub name: String,
    pub memberships: Vec<String>,
    pub can_login: bool,
    pub is_superuser: bool,
    pub can_create_db: bool,
    pub can_create_role: bool,
    pub can_inherit: bool,
    pub can_replicate: bool,
    pub can_bypass_rls: bool,
    pub connection_limit: i32,
    pub valid_until: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RoleForm {
    pub original_name: Option<String>,
    pub original_memberships: Vec<String>,
    pub name: String,
    pub memberships: Vec<String>,
    pub password: String,
    pub can_login: bool,
    pub is_superuser: bool,
    pub can_create_db: bool,
    pub can_create_role: bool,
    pub can_inherit: bool,
    pub can_replicate: bool,
    pub can_bypass_rls: bool,
    pub connection_limit: String,
    pub valid_until: String,
}

impl RoleForm {
    pub fn new() -> Self {
        Self {
            original_name: None,
            original_memberships: Vec::new(),
            name: String::new(),
            memberships: Vec::new(),
            password: String::new(),
            can_login: true,
            is_superuser: false,
            can_create_db: false,
            can_create_role: false,
            can_inherit: true,
            can_replicate: false,
            can_bypass_rls: false,
            connection_limit: "-1".to_string(),
            valid_until: String::new(),
        }
    }

    pub fn from_role(role: &RoleItem) -> Self {
        Self {
            original_name: Some(role.name.clone()),
            original_memberships: role.memberships.clone(),
            name: role.name.clone(),
            memberships: role.memberships.clone(),
            password: String::new(),
            can_login: role.can_login,
            is_superuser: role.is_superuser,
            can_create_db: role.can_create_db,
            can_create_role: role.can_create_role,
            can_inherit: role.can_inherit,
            can_replicate: role.can_replicate,
            can_bypass_rls: role.can_bypass_rls,
            connection_limit: role.connection_limit.to_string(),
            valid_until: role.valid_until.clone().unwrap_or_default(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum ConfirmAction {
    DropTable {
        schema: String,
        table: String,
    },
    TruncateTable {
        schema: String,
        table: String,
    },
    DropColumn {
        schema: String,
        table: String,
        column: String,
    },
    DropDatabase {
        db_name: String,
    },
    DropRole {
        role_name: String,
    },
    ExecuteSql {
        sql: String,
        read_only: bool,
    },
    ExecuteDdl(String),
    SwitchDatabaseWithOpenTransaction {
        db_name: String,
    },
    DisconnectWithOpenTransaction,
    DropObject {
        object: DbObjectRef,
    },
    DeleteRow {
        schema: String,
        table: String,
        primary_key: Vec<(String, CellValue)>,
    },
    RemoveHaClusterNode {
        cluster_id: String,
        connection_id: String,
    },
    PromoteStandby {
        cluster_id: String,
        connection_id: String,
        old_primary_fenced: bool,
    },
}

#[derive(Debug, Clone)]
pub struct ConfirmDialogState {
    pub is_open: bool,
    pub title: String,
    pub message: String,
    pub action: Option<ConfirmAction>,
}

impl Default for ConfirmDialogState {
    fn default() -> Self {
        Self {
            is_open: false,
            title: String::new(),
            message: String::new(),
            action: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_notes: String,
    pub release_url: String,
    pub checked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub saved_connections: Vec<ConnectionConfig>,
    pub last_connection_id: Option<String>,
    #[serde(default = "default_true")]
    pub dark_mode: bool,
    #[serde(default)]
    pub query_history: Vec<String>,
    #[serde(default)]
    pub ha_clusters: Vec<crate::ha::HaCluster>,
    #[serde(default)]
    pub ha_monitoring: crate::ha::HaMonitoringConfig,
    #[serde(default = "default_true")]
    pub check_for_updates: bool,
    #[serde(default)]
    pub last_update_check: Option<String>,
    #[serde(default)]
    pub update_info: Option<UpdateInfo>,
}

fn default_true() -> bool {
    true
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            saved_connections: vec![ConnectionConfig::default()],
            last_connection_id: None,
            dark_mode: true,
            query_history: Vec::new(),
            ha_clusters: Vec::new(),
            ha_monitoring: crate::ha::HaMonitoringConfig::default(),
            check_for_updates: true,
            last_update_check: None,
            update_info: None,
        }
    }
}

#[cfg(test)]
mod object_browser_tests {
    use super::{ConnectionConfig, DbObjectKind, DbObjectRef};

    #[test]
    fn older_connection_profiles_get_safe_query_timeouts() {
        let profile: ConnectionConfig = serde_json::from_str(
            r#"{"id":"legacy","name":"legacy","host":"localhost","port":5432,"database":"postgres","username":"postgres","password":""}"#,
        )
        .unwrap();
        assert_eq!(profile.statement_timeout_seconds, 60);
        assert_eq!(profile.lock_timeout_seconds, 5);
    }

    #[test]
    fn object_sql_quotes_identifiers_and_targets_overloads() {
        let table = DbObjectRef {
            kind: DbObjectKind::Table,
            schema: Some("odd\"schema".to_string()),
            name: "odd\"table".to_string(),
            identity_arguments: None,
        };
        assert_eq!(table.qualified_name(), "\"odd\"\"schema\".\"odd\"\"table\"");
        assert_eq!(
            table.drop_sql(),
            "DROP TABLE \"odd\"\"schema\".\"odd\"\"table\";"
        );
        assert_eq!(
            table.rename_sql("new\"table").as_deref(),
            Some("ALTER TABLE \"odd\"\"schema\".\"odd\"\"table\" RENAME TO \"new\"\"table\";")
        );

        let function = DbObjectRef {
            kind: DbObjectKind::Function,
            schema: Some("public".to_string()),
            name: "lookup".to_string(),
            identity_arguments: Some("integer, text".to_string()),
        };
        assert_eq!(
            function.drop_sql(),
            "DROP FUNCTION \"public\".\"lookup\"(integer, text);"
        );
    }

    #[test]
    fn extension_rename_is_not_generated() {
        let extension = DbObjectRef {
            kind: DbObjectKind::Extension,
            schema: None,
            name: "sample".to_string(),
            identity_arguments: None,
        };
        assert!(extension.rename_sql("renamed").is_none());
    }

    #[test]
    fn generated_table_definition_query_scopes_catalog_lookup() {
        let table = DbObjectRef {
            kind: DbObjectKind::Table,
            schema: Some("odd'schema".to_string()),
            name: "users".to_string(),
            identity_arguments: None,
        };
        let query = table.generate_sql_query();
        assert!(query.contains("n.nspname = 'odd''schema'"));
        assert!(query.contains("c.relname = 'users'"));
        assert!(query.contains("CREATE TABLE"));
    }
}
