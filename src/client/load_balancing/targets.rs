use super::WorkerConfig;
use crate::client::Client;
use crate::leak;

/// An immutable set of worker clients shared by the load-balancing strategies.
///
/// The slice is leaked because workers and their clients live for the whole
/// process lifetime.
pub(crate) struct Targets {
    targets: &'static [Client],
}

impl Targets {
    pub(crate) fn new(configs: &[&'static WorkerConfig]) -> Self {
        let targets = configs
            .iter()
            .map(|config| Client::new(config))
            .collect::<Vec<_>>();
        Self {
            targets: leak!(targets),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.targets.len()
    }

    pub(crate) fn get(&self, index: usize) -> Client {
        self.targets[index % self.targets.len()].clone()
    }

    pub(crate) fn as_slice(&self) -> &'static [Client] {
        self.targets
    }
}
