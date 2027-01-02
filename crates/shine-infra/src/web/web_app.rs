use crate::{
    db::redis::RedisPoolStatus,
    health::HealthService,
    session::SessionStore,
    telemetry::TelemetryService,
    web::{
        middlewares::{PoweredBy, SecurityHeaders},
        responses::{Problem, ProblemConfig},
        ApiUrl, FeatureConfig, WebAppConfig,
    },
};
use anyhow::{anyhow, Error as AnyError};
use axum::{
    http::{header, Method},
    routing::Router,
    Extension,
};
use axum_server::Handle;
use regex::bytes::Regex;
use rustls::{
    pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer},
    ServerConfig,
};
use serde::de::DeserializeOwned;
use shine_core::tokio::TaskSupervisor;
use std::{env, fmt::Debug, fs, future::Future, net::SocketAddr, pin::Pin, time::Duration as StdDuration};
use tokio::{net::TcpListener, runtime::Runtime, signal, sync::Notify, time::sleep};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tracing::{instrument, level_filters::LevelFilter};
use tracing_log::LogTracer;
use tracing_subscriber::EnvFilter;
use utoipa::{
    openapi::{
        content::ContentBuilder, response::ResponseBuilder, ComponentsBuilder, OpenApi as OpenApiDoc, OpenApiBuilder,
        Ref,
    },
    OpenApi, ToSchema,
};
use utoipa_axum::router::OpenApiRouter;
use utoipa_swagger_ui::{Config as SwaggerConfig, SwaggerUi};

use std::sync::Arc;

type ShutdownHook = Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + 'static>;

#[derive(OpenApi)]
#[openapi(paths(), components(), tags())]
struct ApiDoc;

impl ApiDoc {
    pub fn with_default_components() -> OpenApiDoc {
        let mut doc = ApiDoc::openapi();

        let problem = ResponseBuilder::new()
            .description("Problem details of the failed request")
            .content(
                "application/json",
                ContentBuilder::new()
                    .schema(Some(Ref::from_schema_name(Problem::name())))
                    .build(),
            );
        let components: utoipa::openapi::Components = ComponentsBuilder::new()
            .schema_from::<ApiUrl>()
            .schema_from::<Problem>()
            .response(Problem::name(), problem.build())
            .build();
        let comp_doc = OpenApiBuilder::new().components(Some(components)).build();
        doc.merge(comp_doc);

        doc
    }
}

/// Lets the application ask for the shutdown of the running web app, as a termination signal does: the
/// shutdown hooks run, then the server drains and stops. For a service that cannot go on without something
/// that ended, so the platform restarts it instead of leaving it half alive.
#[derive(Clone, Default)]
pub struct ShutdownHandle {
    requested: Arc<Notify>,
}

impl ShutdownHandle {
    /// Asks for the shutdown. It is kept if nobody waits for it yet.
    pub fn request(&self, reason: &str) {
        tracing::warn!("Shutdown requested: {reason}");
        self.requested.notify_one();
    }

    async fn requested(&self) {
        self.requested.notified().await;
    }
}

/// Waits for a reason to stop.
async fn shutdown_signal(requested: &ShutdownHandle, supervisor: &TaskSupervisor) {
    let ctrl_c = async {
        signal::ctrl_c().await.expect("failed to install Ctrl+C handler");
        tracing::warn!("Received ctrl-c, shutting down the server...")
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("Failed to install signal handler")
            .recv()
            .await;
        tracing::warn!("Received SIGTERM, shutting down the server...")
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
        _ = requested.requested() => {},
        task = supervisor.wait_failed() => {
            tracing::warn!("The task {task} stopped unexpectedly, shutting down the server...");
        },
    }
}

async fn run_shutdown_hooks(shutdown_hooks: Vec<ShutdownHook>) {
    for hook in shutdown_hooks {
        hook().await;
    }
}

/// What ends the web app: a termination signal or a request, then the shutdown hooks.
struct AppShutdown {
    hooks: Vec<ShutdownHook>,
    requested: ShutdownHandle,
    supervisor: TaskSupervisor,
}

/// Waits for the reason to stop, then runs the hooks; the server is told to drain once it returns. The
/// supervised tasks are expected to end from the reason on, so they are not reported as failed.
async fn graceful_shutdown(shutdown: AppShutdown) {
    shutdown_signal(&shutdown.requested, &shutdown.supervisor).await;
    shutdown.supervisor.shutdown_started();
    run_shutdown_hooks(shutdown.hooks).await;
}

/// The shutdown of the TLS server, which has to be told to drain.
async fn graceful_shutdown_tls(handle: Handle<SocketAddr>, shutdown: AppShutdown) {
    graceful_shutdown(shutdown).await;
    handle.graceful_shutdown(Some(StdDuration::from_secs(10)));

    loop {
        sleep(StdDuration::from_secs(1)).await;
        tracing::info!("alive connections: {}", handle.connection_count());
    }
}

pub trait WebApplication {
    type AppConfig: FeatureConfig + DeserializeOwned + Debug + Send + Sync + 'static;
    type AppState: Clone + Send + Sync + 'static;

    fn feature_name(&self) -> &'static str {
        Self::AppConfig::NAME
    }

    fn create(
        &self,
        config: &WebAppConfig<Self::AppConfig>,
        context: &mut AppBuildContext,
        router: &mut OpenApiRouter<Self::AppState>,
    ) -> impl Future<Output = Result<Self::AppState, AnyError>> + Send;
}

#[derive(Clone)]
pub struct CoreServices {
    pub session_store: Arc<SessionStore>,
    /// Watches the background tasks that must live as long as the service. A task that ends before the
    /// shutdown stops the whole service gracefully, so the platform restarts it.
    pub task_supervisor: TaskSupervisor,
}

pub struct AppBuildContext<'a> {
    core_services: &'a CoreServices,
    health_service: &'a mut HealthService,
    shutdown_hooks: &'a mut Vec<ShutdownHook>,
    shutdown_handle: ShutdownHandle,
}

impl<'a> AppBuildContext<'a> {
    pub fn new(
        core_services: &'a CoreServices,
        health_service: &'a mut HealthService,
        shutdown_hooks: &'a mut Vec<ShutdownHook>,
        shutdown_handle: ShutdownHandle,
    ) -> Self {
        Self {
            core_services,
            health_service,
            shutdown_hooks,
            shutdown_handle,
        }
    }

    /// The handle the application asks for its own shutdown with.
    pub fn shutdown_handle(&self) -> ShutdownHandle {
        self.shutdown_handle.clone()
    }

    pub fn core_services(&self) -> &CoreServices {
        self.core_services
    }

    pub fn add_health_provider<P: crate::health::StatusProvider>(&mut self, provider: P) {
        self.health_service.add_provider(provider);
    }

    pub fn add_shutdown_hook<F, Fut>(&mut self, hook: F)
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.shutdown_hooks.push(Box::new(move || Box::pin(hook())));
    }
}

fn create_cors_layer(allowed_origins: Vec<Regex>) -> Result<CorsLayer, AnyError> {
    let cors = CorsLayer::default()
        .allow_origin(AllowOrigin::predicate(move |origin, _| {
            let origin = origin.as_bytes();
            allowed_origins.iter().any(|r| r.is_match(origin))
        }))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::PATCH,
            Method::OPTIONS,
        ])
        .allow_headers([header::CONTENT_TYPE, header::AUTHORIZATION, header::ACCEPT])
        .expose_headers([header::HeaderName::from_static(crate::telemetry::TRACE_ID_HEADER)])
        .allow_credentials(true);
    Ok(cors)
}

async fn load_app_config<A: WebApplication>() -> Result<WebAppConfig<A::AppConfig>, AnyError> {
    let args: Vec<String> = env::args().collect();
    let stage = args.get(1).ok_or(anyhow!("Missing config stage parameter"))?.clone();

    // initialize a pre-init logger
    let _pre_init_log_guard = {
        LogTracer::init().expect("Failed to set log tracer");
        let env_filter = EnvFilter::builder()
            .with_default_directive(LevelFilter::INFO.into())
            .from_env_lossy();
        let pre_init_log = tracing_subscriber::fmt().with_env_filter(env_filter).compact().finish();
        tracing::dispatcher::set_default(&pre_init_log.into())
    };

    log::trace!(target: crate::telemetry::SELF_TEST_TARGET, "init-trace - log: ok");
    log::debug!(target: crate::telemetry::SELF_TEST_TARGET, "init-debug - log: ok");
    log::info!(target: crate::telemetry::SELF_TEST_TARGET, "init-info  - log: ok");
    log::warn!(target: crate::telemetry::SELF_TEST_TARGET, "init-warn  - log: ok");
    log::error!(target: crate::telemetry::SELF_TEST_TARGET, "init-error - log: ok");
    tracing::trace!(target: crate::telemetry::SELF_TEST_TARGET, "init-trace - tracing: ok");
    tracing::debug!(target: crate::telemetry::SELF_TEST_TARGET, "init-debug - tracing: ok");
    tracing::info!(target: crate::telemetry::SELF_TEST_TARGET, "init-info  - tracing: ok");
    tracing::warn!(target: crate::telemetry::SELF_TEST_TARGET, "init-warn  - tracing: ok");
    tracing::error!(target: crate::telemetry::SELF_TEST_TARGET, "init-error - tracing: ok");

    let config = WebAppConfig::<A::AppConfig>::load(&stage, None).await?;
    config.feature().validate()?;
    tracing::info!("pre-init completed");

    Ok(config)
}

#[instrument(skip(config, app))]
async fn create_web_app<A: WebApplication>(
    config: WebAppConfig<A::AppConfig>,
    app: &A,
) -> Result<(Router<()>, AppShutdown), AnyError> {
    tracing::trace!("Creating telemetry service...");
    let telemetry_service = TelemetryService::new(app.feature_name(), config.telemetry()).await?;
    tracing::trace!("Creating health service...");
    let mut health_service = HealthService::new(app.feature_name(), &config)?;
    tracing::trace!("Creating problem service...");
    let problem_service = ProblemConfig::new(config.service().full_problem_response);
    tracing::trace!("Creating in-flight service...");
    let in_flight_service = crate::health::InFlightService::new();
    tracing::trace!("Creating current user service...");
    let session_store = Arc::new(SessionStore::from_config(&config.core().stage, config.service()).await?);
    let shutdown_handle = ShutdownHandle::default();
    let task_supervisor = TaskSupervisor::new();
    let core_services = CoreServices {
        session_store: Arc::clone(&session_store),
        task_supervisor: task_supervisor.clone(),
    };

    tracing::trace!("Creating layer...");
    let cors_layer = create_cors_layer(config.service().allowed_origins.clone())?;
    let powered_by_layer = if config.service().expose_powered_by {
        Some(PoweredBy::from_service_info(
            app.feature_name(),
            &config.core().version,
        )?)
    } else {
        None
    };

    // The request span carries backend attributes and correlates handler and completion events.
    // Console logging suppresses the span prefix while retaining events emitted inside it.
    let trace_layer = telemetry_service.create_layer();
    // Register built-in status providers
    health_service.add_provider(crate::health::UptimeStatus::new());
    health_service.add_provider(in_flight_service.clone());
    health_service.add_provider(RedisPoolStatus::with_name(
        "sessionRedis",
        session_store.redis_pool().clone(),
    ));

    tracing::trace!("Creating common routes...");
    let mut router = OpenApiRouter::new();
    router = router.nest(&format!("/{}", app.feature_name()), health_service.create_router());
    router = router.nest(&format!("/{}", app.feature_name()), telemetry_service.create_router());

    tracing::trace!("Creating app state...");
    let mut shutdown_hooks: Vec<ShutdownHook> = Vec::new();
    let mut app_context = AppBuildContext::new(
        &core_services,
        &mut health_service,
        &mut shutdown_hooks,
        shutdown_handle.clone(),
    );
    let app_state = app.create(&config, &mut app_context, &mut router).await?;

    tracing::trace!("Setting up open API...");
    let (router, open_api) = router.split_for_parts();
    let router = if config.service().expose_api_docs {
        let mut doc = ApiDoc::with_default_components();
        doc.merge(open_api);

        let swagger = SwaggerUi::new(format!("/{}/doc/swagger-ui", app.feature_name()))
            .url(format!("/{}/doc/openapi.json", app.feature_name()), doc)
            .config(
                SwaggerConfig::default()
                    .with_credentials(true)
                    .show_common_extensions(true),
            );
        router.merge(swagger)
    } else {
        router
    };

    tracing::trace!("Creating app routes...");
    Ok((
        router
            .layer(Extension(session_store))
            .layer(problem_service.into_layer())
            .layer(in_flight_service.create_layer())
            .layer(tower::util::option_layer(powered_by_layer))
            .layer(SecurityHeaders::default())
            .layer(cors_layer)
            .layer(trace_layer)
            .with_state(app_state),
        AppShutdown {
            hooks: shutdown_hooks,
            requested: shutdown_handle,
            supervisor: task_supervisor,
        },
    ))
}

fn create_tls_config(cert: &[u8], key: &[u8]) -> Result<ServerConfig, AnyError> {
    let certs = CertificateDer::pem_slice_iter(cert).collect::<Result<Vec<_>, _>>()?;
    let mut keys = PrivateKeyDer::pem_slice_iter(key);
    let key = keys
        .next()
        .ok_or_else(|| anyhow!("The private key file contains no keys"))??;
    if keys.next().transpose()?.is_some() {
        return Err(anyhow!("The private key file contains multiple keys"));
    }

    let mut config = ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(config)
}

async fn start_web_app<A: WebApplication>(app: A) -> Result<(), AnyError> {
    let config = load_app_config::<A>().await?;
    let (router, shutdown) = create_web_app(config.clone(), &app).await?;
    tracing::error!(
        "Starting web app [{}@{}], stage: [{}]",
        app.feature_name(),
        config.core().version,
        config.core().stage
    );

    let addr = SocketAddr::from(([0, 0, 0, 0], config.service().port));

    if let Some(tls_config) = &config.service().tls {
        tracing::info!("Starting service on https://{addr:?} ...");
        let cert = fs::read(&tls_config.cert)?;
        let key = fs::read(&tls_config.key)?;
        let config = tokio::task::spawn_blocking(move || create_tls_config(&cert, &key)).await??;
        let config = axum_server::tls_rustls::RustlsConfig::from_config(Arc::new(config));

        let handle = Handle::new();
        tokio::spawn(graceful_shutdown_tls(handle.clone(), shutdown));

        axum_server::bind_rustls(addr, config)
            .handle(handle)
            .serve(router.into_make_service())
            .await
            .map_err(|e| anyhow!(e))
    } else {
        tracing::info!("Starting service on http://{addr:?} ...");
        let listener = TcpListener::bind(&addr).await.unwrap();
        axum::serve(listener, router)
            .with_graceful_shutdown(graceful_shutdown(shutdown))
            .await
            .map_err(|e| anyhow!(e))
    }
}

pub fn run_web_app<A: WebApplication>(app: A) {
    let rt = Runtime::new().unwrap();
    let handle = rt.handle();

    if let Err(err) = handle.block_on(start_web_app(app)) {
        eprintln!("[ERROR] {err}");
        if let Some(cause) = err.source() {
            eprintln!();
            eprintln!("Caused by:");
            let mut cause = Some(cause);
            let mut i = 0;
            while let Some(e) = cause {
                eprintln!("   {i}: {e}");
                cause = e.source();
                i += 1;
            }
        }
        panic!();
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use std::{path::Path, time::Duration};
    use tokio::time::timeout;

    fn tls_pem() -> (Vec<u8>, Vec<u8>) {
        let certificates = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("certificates");
        (
            fs::read(certificates.join("scytta.crt")).unwrap(),
            fs::read(certificates.join("scytta.key")).unwrap(),
        )
    }

    #[test]
    fn tls_config_uses_an_explicit_provider_without_changing_the_global_default() {
        let global_provider = rustls::crypto::CryptoProvider::get_default().map(Arc::as_ptr);
        let (cert, key) = tls_pem();

        let config = create_tls_config(&cert, &key).unwrap();

        assert_eq!(config.alpn_protocols, vec![b"h2".to_vec(), b"http/1.1".to_vec()]);
        assert_eq!(
            rustls::crypto::CryptoProvider::get_default().map(Arc::as_ptr),
            global_provider
        );
    }

    #[test]
    fn tls_config_rejects_invalid_certificates_and_missing_keys() {
        let (cert, key) = tls_pem();
        let invalid_cert = b"-----BEGIN CERTIFICATE-----\n!\n-----END CERTIFICATE-----\n";

        assert!(create_tls_config(invalid_cert, &key).is_err());
        assert!(create_tls_config(&cert, b"").is_err());
    }

    #[test]
    fn tls_config_rejects_multiple_private_keys() {
        let (cert, mut key) = tls_pem();
        key.push(b'\n');
        key.extend_from_within(..);

        let error = create_tls_config(&cert, &key).unwrap_err();

        assert!(error.to_string().contains("multiple keys"), "{error}");
    }

    #[tokio::test]
    async fn a_request_ends_the_wait_for_a_shutdown() {
        let handle = ShutdownHandle::default();
        let waiting = tokio::spawn({
            let handle = handle.clone();
            async move { handle.requested().await }
        });

        handle.request("test");

        assert!(timeout(Duration::from_secs(5), waiting).await.is_ok());
    }

    #[tokio::test]
    async fn a_request_made_before_anyone_waits_is_kept() {
        let handle = ShutdownHandle::default();
        handle.request("test");

        assert!(timeout(Duration::from_secs(5), handle.requested()).await.is_ok());
    }

    #[tokio::test]
    async fn a_request_ends_the_shutdown_signal() {
        let (supervisor, handle) = (TaskSupervisor::new(), ShutdownHandle::default());
        handle.request("test");

        let ended = timeout(Duration::from_secs(5), shutdown_signal(&handle, &supervisor)).await;

        assert!(ended.is_ok());
    }

    #[tokio::test]
    async fn a_supervised_task_that_ended_unexpectedly_ends_the_shutdown_signal() {
        let (supervisor, handle) = (TaskSupervisor::new(), ShutdownHandle::default());
        // It ended before anyone waits: the failure is still seen.
        supervisor.spawn("worker", async {}).await.unwrap();

        let ended = timeout(Duration::from_secs(5), shutdown_signal(&handle, &supervisor)).await;

        assert!(ended.is_ok());
    }

    #[tokio::test]
    async fn a_supervised_task_that_ends_once_the_shutdown_started_does_not_end_the_shutdown_signal() {
        let (supervisor, handle) = (TaskSupervisor::new(), ShutdownHandle::default());

        supervisor.shutdown_started();
        supervisor.spawn("worker", async {}).await.unwrap();

        let ended = timeout(Duration::from_millis(100), shutdown_signal(&handle, &supervisor)).await;

        assert!(ended.is_err());
    }

    #[test]
    fn the_openapi_document_describes_the_problem_response_by_the_real_type() {
        let doc = serde_json::to_value(ApiDoc::with_default_components()).unwrap();

        let fields = &doc["components"]["schemas"]["Problem"]["properties"];
        for field in ["status", "type", "instance", "detail", "extension", "sensitive"] {
            assert!(fields.get(field).is_some(), "`{field}` is not described: {fields}");
        }
        assert_eq!(
            doc["components"]["responses"]["Problem"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/Problem"
        );
    }
}
