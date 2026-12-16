# Upgrading from 0.3.x to 0.4

**No database migration.** The migrations in `forge-jobs` 0.4 are the same
files as in 0.3.7, so a database on 0.3.7 is already on the 0.4 schema. From an
older 0.3.x, the pending migrations run when the storage opens, as always.

What changes is the build and some Rust types. Most applications need steps 1
and 2 only.

## Steps

1. **Use Rust 1.100 or newer.** Every forge crate now declares it.

2. **Bump every forge crate together**, then run `cargo update`:

   ```toml
   forge-jobs     = "0.4"
   forge-jobs-api = "0.4"
   forge-jobs-ui  = "0.4"
   ```

   With npm, move `@dandush03/jobs-vue` and `@dandush03/charts-vue` together too.

3. **If you pass `sqlx` types to or from `forge-jobs`, move your own `sqlx` to
   0.9.** This applies to `PostgresStorage::pool()`, `SqliteStorage::read_pool()`
   and `write_pool()`, and `PostgresConfig::pg_connect_options()` and
   `maintenance_connect_options()`. On 0.8 the compiler reports mismatched types
   with the same name. In your own code, `sqlx` 0.9 also:
   - takes only `&'static str` in `query*()`. Wrap SQL built at run time in
     `sqlx::AssertSqlSafe(sql)`, after checking every value is bound.
   - drops the combined features: `runtime-tokio-rustls` becomes
     `runtime-tokio` plus `tls-rustls-ring` or `tls-rustls-aws-lc-rs`.

   If you don't share types, your `sqlx` can stay on 0.8 next to it.

4. **If you use `forge-jobs-api` with `default-features = false`, name a
   backend and TLS.** They used to come from `forge-jobs` regardless:

   ```toml
   forge-jobs-api = { version = "0.4", default-features = false, features = ["postgres", "tls-rustls-aws-lc-rs"] }
   ```

   **The default TLS backend is now `aws-lc-rs`, not `ring`**, in `forge-jobs`
   and `forge-jobs-api`. It adds post-quantum key exchange, which
   [Postgres must also allow](../README.md#features). With default features there is nothing to change, but
   the build needs a C compiler (the default `sqlite` feature already did). If
   your application uses `ring`, keep one backend by turning the defaults off in
   every forge crate you depend on:

   ```toml
   forge-jobs     = { version = "0.4", default-features = false, features = ["sqlite", "postgres", "tls-rustls-ring"] }
   forge-jobs-api = { version = "0.4", default-features = false, features = ["sqlite", "postgres", "tls-rustls-ring"] }
   ```

5. **Fix what the compiler reports:**

   | You have | Change |
   |---|---|
   | a `StatusRequest { status }` literal | add `queue_name: None` |
   | a custom `QueueIpc` that builds `QueueOverview`, `TimelineBucket`, `CronSchedule` or `JobInspect` by hand | set the new fields, with their `Default` or `false`/`None` |
   | code using the `cron::Schedule` from `parse_cron` | move your `cron` to 0.17 |

   The compiler will *not* report this one: a custom `JobQueue` storage that
   matches `FinalizeOutcome` sends the new `DoneAndDelete` to its `_` arm. Handle
   it there before enabling `delete_on_success`.

   New methods on `JobHandler`, `JobQueue` and `QueueIpc` have defaults, so
   existing implementations keep compiling.

6. **If you set `PGHOSTADDR` or `hostaddr`**, check it: `sqlx` now follows
   `libpq`. It sets the address to connect to, while `host` is still the name
   checked by TLS.

## Rolling out

0.3.7 and 0.4 processes can share a database during a rolling deploy, because
the schema is the same. Rolling back to 0.3.7 needs no database step either.

The exception is the new queue policies (`QueuePolicy::delete_on_success`,
`never_dead`). They are off by default, are not stored in the database, and
0.3.x does not know them. **Deploy 0.4 everywhere first, then turn them on**, in
every process that opens the database. Turn them off again before rolling back.

Back up the database first, as with any upgrade.
