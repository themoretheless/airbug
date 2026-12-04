//! Real loopback OTLP collector for the current-thread runtime regression.
use opentelemetry_proto::tonic::collector::{logs::v1::*, metrics::v1::*, trace::v1::*};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Clone, Default)]
struct Receiver(Arc<[AtomicUsize; 3]>);
macro_rules! service {
    ($module:ident, $trait:ident, $request:ty, $response:ty, $field:ident, $index:expr) => {
        #[tonic::async_trait]
        impl $module::$trait for Receiver {
            async fn export(
                &self,
                request: tonic::Request<$request>,
            ) -> Result<tonic::Response<$response>, tonic::Status> {
                assert_eq!(request.metadata().get("x-airbug-test").unwrap(), "1");
                assert!(!request.into_inner().$field.is_empty());
                self.0[$index].fetch_add(1, Ordering::SeqCst);
                Ok(tonic::Response::new(<$response>::default()))
            }
        }
    };
}
service!(
    trace_service_server,
    TraceService,
    ExportTraceServiceRequest,
    ExportTraceServiceResponse,
    resource_spans,
    0
);
service!(
    metrics_service_server,
    MetricsService,
    ExportMetricsServiceRequest,
    ExportMetricsServiceResponse,
    resource_metrics,
    1
);
service!(
    logs_service_server,
    LogsService,
    ExportLogsServiceRequest,
    ExportLogsServiceResponse,
    resource_logs,
    2
);

pub(super) struct Collector {
    pub endpoint: String,
    receiver: Receiver,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Collector {
    pub fn start() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let receiver = Receiver::default();
        let service = receiver.clone();
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                let gzip = tonic::codec::CompressionEncoding::Gzip;
                let server = tonic::transport::Server::builder()
                    .add_service(
                        trace_service_server::TraceServiceServer::new(service.clone())
                            .accept_compressed(gzip),
                    )
                    .add_service(
                        metrics_service_server::MetricsServiceServer::new(service.clone())
                            .accept_compressed(gzip),
                    )
                    .add_service(
                        logs_service_server::LogsServiceServer::new(service)
                            .accept_compressed(gzip),
                    )
                    .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener));
                tokio::select! {
                    result = server => result.unwrap(),
                    _ = stopped => {},
                }
            });
        });
        Self {
            endpoint,
            receiver,
            stop: Some(stop),
            thread: Some(thread),
        }
    }
    pub fn assert_received(&self) {
        for (index, count) in self.receiver.0.iter().enumerate() {
            assert!(
                count.load(Ordering::SeqCst) > 0,
                "signal {index} was not delivered"
            );
        }
    }
}
impl Drop for Collector {
    fn drop(&mut self) {
        let _ = self.stop.take().unwrap().send(());
        self.thread.take().unwrap().join().unwrap();
    }
}
