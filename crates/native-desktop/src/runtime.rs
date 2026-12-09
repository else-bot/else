//! The desktop glue's own Tokio runtime: the local server's start, the
//! updaters and their child processes run on it, away from NSH's engine
//! thread, which awaits their results through Tokio's channels (they need
//! no runtime on the receiving side).

use std::sync::OnceLock;

pub fn handle() -> &'static tokio::runtime::Handle {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("else-desktop")
                .enable_all()
                .build()
                .expect("the desktop runtime starts")
        })
        .handle()
}
