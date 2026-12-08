## Conventions

- Borrow first. .clone() is a last resort, not a default fix for the
  borrow checker. If you reach for .clone(), justify it in a comment.
- Errors: ? propagation everywhere. Wrap external errors with thiserror
  variants. Log at the boundary (route handler), return below.
- Async: every IO is non-blocking. No std::fs, std::net, std::thread::sleep
  inside async fn. Use tokio::* or spawn_blocking explicitly.
- Naming: snake_case for fns/vars, CamelCase for types, SCREAMING_SNAKE
  for consts. Modules are singular nouns (handler, not handlers).

## Banned patterns

- No unwrap() or expect() outside tests/ and src/main.rs.
- No raw SQL strings; use sqlx::query! macros for compile-time checks.
- No .clone() in hot loops without a comment.
- No unsafe blocks without // SAFETY: explaining the invariant.

## Lints

- clippy at deny level for warnings.
- rustfmt enforced in CI.
- cargo deny for license + advisory checks.