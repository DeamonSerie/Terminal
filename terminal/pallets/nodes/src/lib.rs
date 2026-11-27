#![cfg_attr(not(feature = "std"), no_std)]

use codec::{Decode, Encode};
use frame_support::{
    pallet_prelude::*,
    traits::{Currency, ReservableCurrency},
};
use frame_system::pallet_prelude::*;
use sp_runtime::traits::{Saturating, Zero};
use sp_std::vec::Vec;
use terminal_primitives::{NodeLiveness, SubnetId};

pub use pallet::*;

#[frame_support::pallet]
pub mod pallet {
    use super::*;

    pub type BalanceOf<T> =
        <<T as Config>::Currency as Currency<<T as frame_system::Config>::AccountId>>::Balance;

    #[pallet::config]
    pub trait Config: frame_system::Config + pallet_balances::Config {
        type RuntimeEvent: From<Event<Self>> + IsType<<Self as frame_system::Config>::RuntimeEvent>;
        type Currency: Currency<Self::AccountId> + ReservableCurrency<Self::AccountId>;
        #[pallet::constant]
        type MinNodeStake: Get<BalanceOf<Self>>;
        #[pallet::constant]
        type HeartbeatTimeout: Get<BlockNumberFor<Self>>;
        #[pallet::constant]
        type MaxNodes: Get<u32>;
        type WeightInfo: WeightInfo;
    }

    #[pallet::pallet]
    pub struct Pallet<T>(_);

    #[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
    pub struct NodeInfo<AccountId, Balance, BlockNumber> {
        pub account: AccountId,
        pub stake: Balance,
        pub registered_at: BlockNumber,
        pub active: bool,
    }

    #[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
    pub struct NodeResources {
        pub total_cpu_cores: u32,
        pub total_gpu_devices: u32,
        pub total_ram_bytes: u64,
        pub contribution_bps: u16,
    }

    #[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
    pub struct NodeMetrics {
        pub cpu_utilization_bps: u32,
        pub gpu_utilization_bps: u32,
        pub ram_used_bytes: u64,
        pub active_tasks: u32,
        pub timestamp: u64,
    }

    #[pallet::storage]
    pub type Nodes<T: Config> =
        StorageMap<_, Blake2_128Concat, T::AccountId, NodeInfo<T::AccountId, BalanceOf<T>, BlockNumberFor<T>>>;

    #[pallet::storage]
    pub type NodeResourcesStore<T: Config> =
        StorageMap<_, Blake2_128Concat, T::AccountId, NodeResources>;

    #[pallet::storage]
    pub type NodeHeartbeat<T: Config> = StorageMap<_, Blake2_128Concat, T::AccountId, BlockNumberFor<T>>;

    #[pallet::storage]
    pub type NodeLivenessStore<T: Config> =
        StorageMap<_, Blake2_128Concat, T::AccountId, NodeLiveness>;

    #[pallet::storage]
    pub type NodeMetricsStore<T: Config> =
        StorageMap<_, Blake2_128Concat, T::AccountId, NodeMetrics>;

    #[pallet::storage]
    pub type NodeOwnedSubnet<T: Config> = StorageMap<_, Blake2_128Concat, T::AccountId, SubnetId>;

    #[pallet::storage]
    pub type Leader<T: Config> = StorageValue<_, T::AccountId>;

    #[pallet::event]
    #[pallet::generate_deposit(pub(super) fn deposit_event)]
    pub enum Event<T: Config> {
        NodeRegistered { node: T::AccountId, stake: BalanceOf<T> },
        NodeUpdated { node: T::AccountId },
        NodeHeartbeat { node: T::AccountId, block: BlockNumberFor<T> },
        NodeUnregistered { node: T::AccountId },
        NodeMarkedDead { node: T::AccountId },
        LeaderChanged { new_leader: T::AccountId },
        LeaderCleared,
    }

    #[pallet::error]
    pub enum Error<T> {
        NodeNotFound,
        NodeAlreadyRegistered,
        InsufficientStake,
        TooManyNodes,
        NotNode,
        NodeAlive,
        NoEligibleLeader,
    }

    #[pallet::call]
    impl<T: Config> Pallet<T> {
        #[pallet::weight(<T as Config>::WeightInfo::register_node())]
        pub fn register_node(origin: OriginFor<T>, resources: NodeResources) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(!Nodes::<T>::contains_key(&who), Error::<T>::NodeAlreadyRegistered);
            ensure!(Nodes::<T>::iter().count() < T::MaxNodes::get() as usize, Error::<T>::TooManyNodes);

            let stake = T::MinNodeStake::get();
            T::Currency::reserve(&who, stake)?;

            let now = frame_system::Pallet::<T>::block_number();
            Nodes::<T>::insert(
                &who,
                NodeInfo {
                    account: who.clone(),
                    stake,
                    registered_at: now,
                    active: true,
                },
            );
            NodeResourcesStore::<T>::insert(&who, resources);
            NodeLivenessStore::<T>::insert(&who, NodeLiveness::Alive);
            NodeHeartbeat::<T>::insert(&who, now);

            Self::deposit_event(Event::NodeRegistered { node: who, stake });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::update_resources())]
        pub fn update_resources(origin: OriginFor<T>, resources: NodeResources) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(Nodes::<T>::contains_key(&who), Error::<T>::NotNode);
            NodeResourcesStore::<T>::insert(&who, resources);
            Self::deposit_event(Event::NodeUpdated { node: who });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::heartbeat())]
        pub fn heartbeat(origin: OriginFor<T>) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(Nodes::<T>::contains_key(&who), Error::<T>::NotNode);
            let now = frame_system::Pallet::<T>::block_number();
            NodeHeartbeat::<T>::insert(&who, now);
            NodeLivenessStore::<T>::insert(&who, NodeLiveness::Alive);
            Self::deposit_event(Event::NodeHeartbeat { node: who, block: now });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::unregister_node())]
        pub fn unregister_node(origin: OriginFor<T>) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let info = Nodes::<T>::get(&who).ok_or(Error::<T>::NodeNotFound)?;
            T::Currency::unreserve(&who, info.stake);
            Nodes::<T>::remove(&who);
            NodeResourcesStore::<T>::remove(&who);
            NodeHeartbeat::<T>::remove(&who);
            NodeLivenessStore::<T>::remove(&who);
            NodeMetricsStore::<T>::remove(&who);
            if NodeOwnedSubnet::<T>::contains_key(&who) {
                NodeOwnedSubnet::<T>::remove(&who);
            }
            if Leader::<T>::get().as_ref() == Some(&who) {
                Leader::<T>::kill();
                Self::deposit_event(Event::LeaderCleared);
            }
            Self::deposit_event(Event::NodeUnregistered { node: who });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::elect_leader())]
        pub fn elect_leader(origin: OriginFor<T>) -> DispatchResult {
            let _ = origin; // permissionless
            // find active node with highest stake
            let mut best: Option<(BalanceOf<T>, T::AccountId)> = None;
            for (acct, info) in Nodes::<T>::iter() {
                if !info.active {
                    continue;
                }
                let liveness = NodeLivenessStore::<T>::get(&acct).unwrap_or(NodeLiveness::MarkedDead);
                if !matches!(liveness, NodeLiveness::Alive) {
                    continue;
                }
                match &best {
                    None => best = Some((info.stake, acct)),
                    Some((best_stake, _)) if info.stake > *best_stake => {
                        best = Some((info.stake, acct))
                    }
                    Some((best_stake, best_acct)) if info.stake == *best_stake && acct < *best_acct => {
                        best = Some((info.stake, acct))
                    }
                    _ => {}
                }
            }
            let new_leader = best.map(|(_, a)| a).ok_or(Error::<T>::NoEligibleLeader)?;
            let changed = Leader::<T>::get().as_ref() != Some(&new_leader);
            Leader::<T>::put(new_leader.clone());
            if changed {
                Self::deposit_event(Event::LeaderChanged { new_leader });
            }
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::report_dead())]
        pub fn report_dead(origin: OriginFor<T>, node: T::AccountId) -> DispatchResult {
            let _ = ensure_signed(origin)?;
            ensure!(Nodes::<T>::contains_key(&node), Error::<T>::NodeNotFound);
            let now = frame_system::Pallet::<T>::block_number();
            let last = NodeHeartbeat::<T>::get(&node).unwrap_or(Zero::zero());
            let timeout = T::HeartbeatTimeout::get();
            let deadline = last.saturating_add(timeout);
            ensure!(now > deadline, Error::<T>::NodeAlive);

            // mark dead
            NodeLivenessStore::<T>::insert(&node, NodeLiveness::MarkedDead);
            if let Some(mut info) = Nodes::<T>::get(&node) {
                info.active = false;
                Nodes::<T>::insert(&node, info);
            }
            Self::deposit_event(Event::NodeMarkedDead { node: node.clone() });
            // recompute leader if needed
            if Leader::<T>::get().as_ref() == Some(&node) {
                Leader::<T>::kill();
                Self::deposit_event(Event::LeaderCleared);
            }
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::update_metrics())]
        pub fn update_metrics(origin: OriginFor<T>, metrics: NodeMetrics) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(Nodes::<T>::contains_key(&who), Error::<T>::NotNode);
            NodeMetricsStore::<T>::insert(&who, metrics);
            Ok(())
        }
    }

    // WeightInfo trait
    pub trait WeightInfo {
        fn register_node() -> Weight;
        fn update_resources() -> Weight;
        fn heartbeat() -> Weight;
        fn unregister_node() -> Weight;
        fn elect_leader() -> Weight;
        fn report_dead() -> Weight;
        fn update_metrics() -> Weight;
    }

    impl WeightInfo for () {
        fn register_node() -> Weight { Weight::from_parts(10_000, 0) }
        fn update_resources() -> Weight { Weight::from_parts(10_000, 0) }
        fn heartbeat() -> Weight { Weight::from_parts(10_000, 0) }
        fn unregister_node() -> Weight { Weight::from_parts(10_000, 0) }
        fn elect_leader() -> Weight { Weight::from_parts(10_000, 0) }
        fn report_dead() -> Weight { Weight::from_parts(10_000, 0) }
        fn update_metrics() -> Weight { Weight::from_parts(10_000, 0) }
    }
}