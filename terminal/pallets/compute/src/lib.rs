#![cfg_attr(not(feature = "std"), no_std)]

use codec::{Decode, Encode};
use frame_support::pallet_prelude::*;
use frame_system::pallet_prelude::*;
use sp_std::vec::Vec;
use terminal_primitives::SubnetId;

pub use pallet::*;

#[frame_support::pallet]
pub mod pallet {
    use super::*;

    #[pallet::config]
    pub trait Config: frame_system::Config + pallet_nodes::Config + pallet_subnets::Config + pallet_ai_models::Config {
        type RuntimeEvent: From<Event<Self>> + IsType<<Self as frame_system::Config>::RuntimeEvent>;
        type WeightInfo: WeightInfo;
    }

    #[pallet::pallet]
    pub struct Pallet<T>(_);

    #[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
    pub struct ComputeStats {
        pub total_jobs: u64,
        pub total_compute_units: u64,
        pub last_active_block: u64,
    }

    #[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
    pub struct Schedule<AccountId> {
        pub assignments: BoundedVec<(AccountId, u16), ConstU32<100>>,
    }

    #[pallet::storage]
    pub type NodeCompute<T: Config> =
        StorageDoubleMap<_, Blake2_128Concat, SubnetId, Blake2_128Concat, T::AccountId, ComputeStats>;

    #[pallet::storage]
    pub type JobSchedule<T: Config> = StorageMap<_, Blake2_128Concat, u64, Schedule<T::AccountId>>;

    #[pallet::event]
    #[pallet::generate_deposit(pub(super) fn deposit_event)]
    pub enum Event<T: Config> {
        JobScheduled { job_id: u64, node_count: u32 },
        ComputeRecorded { job_id: u64, node: T::AccountId, units: u64 },
    }

    #[pallet::error]
    pub enum Error<T> {
        ScheduleNotFound,
    }

    #[pallet::call]
    impl<T: Config> Pallet<T> {
        #[pallet::weight(<T as Config>::WeightInfo::schedule_job())]
        pub fn schedule_job(origin: OriginFor<T>, job_id: u64, subnet_id: SubnetId, nodes: BoundedVec<T::AccountId, ConstU32<100>>) -> DispatchResult {
            let _ = ensure_signed(origin)?;
            let n = nodes.len() as u16;
            let frac: u16 = if n == 0 { 0 } else { 10000u16 / n };
            let mut assignments: BoundedVec<(T::AccountId, u16), ConstU32<100>> = BoundedVec::default();
            for node in nodes.into_iter() {
                let _ = assignments.try_push((node, frac));
            }
            JobSchedule::<T>::insert(job_id, Schedule::<T::AccountId> { assignments });
            Self::deposit_event(Event::JobScheduled { job_id, node_count: n as u32 });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::record_contribution())]
        pub fn record_contribution(origin: OriginFor<T>, job_id: u64, compute_units: u64) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let _ = (job_id, compute_units, who);
            Ok(())
        }
    }

    pub trait WeightInfo {
        fn schedule_job() -> Weight;
        fn record_contribution() -> Weight;
    }

    impl WeightInfo for () {
        fn schedule_job() -> Weight { Weight::from_parts(10_000, 0) }
        fn record_contribution() -> Weight { Weight::from_parts(10_000, 0) }
    }
}