use refinery::{Migration, Runner};
use shine_infra::{db::postgres::create_postgres_pool, web::TEST_STAGE};
use shine_infra_testing::db::postgres::{get_postgres_cns, get_postgres_cns_direct};
use shine_test::test;
use uuid::Uuid;

fn migrations(table: &str) -> Runner {
    let migrations = [
        Migration::unapplied("V1__create", &format!("CREATE TABLE {table} (id INT PRIMARY KEY)")).unwrap(),
        Migration::unapplied("V2__insert", &format!("INSERT INTO {table} (id) VALUES (1)")).unwrap(),
    ];
    Runner::new(&migrations)
}

#[test]
async fn concurrent_migrations_of_one_track_apply_each_version_once() {
    let pool = create_postgres_pool(TEST_STAGE, &get_postgres_cns()).await.unwrap();
    let direct = create_postgres_pool(TEST_STAGE, &get_postgres_cns_direct())
        .await
        .unwrap();
    let name = format!("lock_test_{}", Uuid::new_v4().simple());
    let table = format!("{name}_data");

    // Without the lock the runs find the same version unapplied and the later ones fail on the objects of the first.
    let mut runs = Vec::new();
    for _ in 0..8 {
        let pool = pool.clone();
        let (name, table) = (name.clone(), table.clone());
        runs.push(tokio::spawn(async move {
            let mut connection = pool.get().await.unwrap();
            connection
                .migrate(&name, migrations(&table))
                .await
                .map(|report| report.applied_migrations().len())
        }));
    }
    let mut applied = Vec::new();
    for run in runs {
        applied.push(run.await.unwrap().expect("a concurrent migration failed"));
    }

    // exactly one run applied the two versions, the others found them applied
    assert_eq!(2, applied.iter().sum::<usize>(), "applied per run: {applied:?}");

    let connection = direct.get().await.unwrap();
    let rows: i64 = connection
        .query_one(format!("SELECT count(*) FROM {table}").as_str(), &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(1, rows);

    connection
        .batch_execute(&format!("DROP TABLE {table}; DROP TABLE __migration__{name}"))
        .await
        .unwrap();
}

#[test]
async fn the_history_of_a_track_is_kept_in_a_table_of_its_name() {
    let pool = create_postgres_pool(TEST_STAGE, &get_postgres_cns()).await.unwrap();
    let name = format!("history_test_{}", Uuid::new_v4().simple());
    let table = format!("{name}_data");

    let mut connection = pool.get().await.unwrap();
    connection.migrate(&name, migrations(&table)).await.unwrap();

    let versions: i64 = connection
        .query_one(format!("SELECT count(*) FROM __migration__{name}").as_str(), &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(2, versions);

    connection
        .batch_execute(&format!("DROP TABLE {table}; DROP TABLE __migration__{name}"))
        .await
        .unwrap();
}
