mod common;

use axum::body::to_bytes;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use common::TestApp;
use openrustsimponpes::error::AppError;

#[tokio::test]
async fn health_returns_ok() {
    let app = TestApp::new().await;
    let res = app.get("/health").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.body, "ok");
}

#[tokio::test]
async fn data_dir_created_with_db_and_folders() {
    let app = TestApp::new().await;
    let dir = &app.state.data_dir;
    assert!(dir.root.join("data.db").is_file());
    assert!(dir.root.join("uploads").is_dir());
    assert!(dir.root.join("backups").is_dir());
    let config = std::fs::read_to_string(dir.root.join("config.toml")).unwrap();
    assert_eq!(config.trim(), "port = 8080");
}

#[tokio::test]
async fn migrations_applied() {
    let app = TestApp::new().await;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_master WHERE name='santri'")
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn pragmas_set() {
    let app = TestApp::new().await;
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(mode, "wal");
    let foreign_keys: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(foreign_keys, 1);
    let busy_timeout: i64 = sqlx::query_scalar("PRAGMA busy_timeout")
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(busy_timeout, 5000);
}

#[tokio::test]
async fn static_htmx_served() {
    let app = TestApp::new().await;
    let res = app.get("/static/htmx.min.js").await;
    assert_eq!(res.status, StatusCode::OK);
    let content_type = res.headers[header::CONTENT_TYPE].to_str().unwrap();
    assert!(
        content_type.starts_with("text/javascript")
            || content_type.starts_with("application/javascript"),
        "unexpected content type: {content_type}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_writes_do_not_fail() {
    let app = TestApp::new().await;
    let tasks: Vec<_> = (0..20)
        .map(|i| {
            let pool = app.state.pool.clone();
            tokio::spawn(async move {
                sqlx::query("INSERT INTO classes(name) VALUES (?)")
                    .bind(format!("Kelas {i}"))
                    .execute(&pool)
                    .await
            })
        })
        .collect();
    for task in tasks {
        task.await.unwrap().expect("insert must not fail");
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM classes")
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(count, 20);
}

#[tokio::test]
async fn errors_render_indonesian_html() {
    let cases = [
        (
            AppError::NotFound,
            StatusCode::NOT_FOUND,
            "Halaman tidak ditemukan",
        ),
        (AppError::Forbidden, StatusCode::FORBIDDEN, "Akses ditolak"),
        (
            AppError::BadRequest("NIS wajib diisi".into()),
            StatusCode::BAD_REQUEST,
            "NIS wajib diisi",
        ),
        (
            AppError::from(anyhow::anyhow!("secret detail")),
            StatusCode::INTERNAL_SERVER_ERROR,
            "Terjadi kesalahan",
        ),
    ];
    for (error, status, text) in cases {
        let res = error.into_response();
        assert_eq!(res.status(), status);
        let content_type = res.headers()[header::CONTENT_TYPE].to_str().unwrap();
        assert!(content_type.starts_with("text/html"));
        let body = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        assert!(body.contains(text), "missing {text:?} in {body}");
        assert!(body.contains("width=device-width"));
        assert!(!body.contains("secret detail"));
    }

    let app = TestApp::new().await;
    let res = app.get("/tidak-ada").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert!(res.body.contains("Halaman tidak ditemukan"));
}

#[tokio::test]
async fn key_columns_refuse_null() {
    let app = TestApp::new().await;
    for sql in [
        "INSERT INTO user_roles(user_id, role) VALUES (NULL, 'admin')",
        "INSERT INTO santri_guardians(santri_id, guardian_id, relation) VALUES (NULL, NULL, 'Ayah')",
    ] {
        let error = sqlx::query(sql)
            .execute(&app.state.pool)
            .await
            .expect_err(sql);
        assert!(error.to_string().contains("NOT NULL"), "{error}");
    }
    for (table, column) in [
        ("user_roles", "user_id"),
        ("user_roles", "role"),
        ("santri_guardians", "santri_id"),
        ("santri_guardians", "guardian_id"),
        ("sessions", "token_hash"),
        ("import_mappings", "signature"),
    ] {
        let not_null: bool =
            sqlx::query_scalar("SELECT \"notnull\" FROM pragma_table_info(?) WHERE name = ?")
                .bind(table)
                .bind(column)
                .fetch_one(&app.state.pool)
                .await
                .unwrap();
        assert!(not_null, "{table}.{column}");
    }
}
