#![cfg_attr(not(feature = "std"), no_std)]

use codec::{Decode, Encode};
use frame_support::pallet_prelude::*;
use frame_support::traits::{Currency, ReservableCurrency};
use frame_system::pallet_prelude::*;
use sp_runtime::traits::{SaturatedConversion, Saturating};
use sp_std::vec::Vec;
use terminal_primitives::{JobStatus, SubnetId};

pub use pallet::*;

#[frame_support::pallet]
pub mod pallet {
    use super::*;

    pub type BalanceOf<T> =
        <<T as Config>::Currency as Currency<<T as frame_system::Config>::AccountId>>::Balance;

    #[pallet::config]
    pub trait Config: frame_system::Config + pallet_balances::Config + pallet_nodes::Config + pallet_subnets::Config + pallet_ai_models::Config + pallet_compute::Config {
        type RuntimeEvent: From<Event<Self>> + IsType<<Self as frame_system::Config>::RuntimeEvent>;
        type Currency: Currency<Self::AccountId> + ReservableCurrency<Self::AccountId>;
        #[pallet::constant]
        type MaxJobsPerSubnet: Get<u32>;
        type WeightInfo: WeightInfo;
    }

    #[pallet::pallet]
    pub struct Pallet<T>(_);

    #[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
    pub struct Job<AccountId, BlockNumber, Balance> {
        pub submitter: AccountId,
        pub subnet_id: SubnetId,
        pub model_id: u32,
        pub input_hash: [u8; 32],
        pub fee_paid: Balance,
        pub status: JobStatus,
        pub created_at: BlockNumber,
        pub deadline: BlockNumber,
    }

    #[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
    pub struct Contribution<AccountId> {
        pub node: AccountId,
        pub partial_output_hash: [u8; 32],
        pub compute_units: u64,
        pub submitted_at: u64,
    }

    #[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
    pub struct JobResult {
        pub output_hash: [u8; 32],
        pub completed_at: u64,
        pub participating_nodes: u32,
    }

    #[pallet::storage]
    pub type Jobs<T: Config> = StorageMap<_, Blake2_128Concat, u64, Job<T::AccountId, BlockNumberFor<T>, BalanceOf<T>>>;

    #[pallet::storage]
    pub type NextJobId<T: Config> = StorageValue<_, u64>;

    #[pallet::storage]
    pub type SubnetJobs<T: Config> =
        StorageMap<_, Blake2_128Concat, SubnetId, BoundedVec<u64, ConstU32<1000>>>;

    #[pallet::storage]
    pub type JobResults<T: Config> = StorageMap<_, Blake2_128Concat, u64, JobResult>;

    #[pallet::storage]
    pub type NodeContributions<T: Config> =
        StorageDoubleMap<_, Blake2_128Concat, u64, Blake2_128Concat, T::AccountId, Contribution<T::AccountId>>;

    #[pallet::event]
    #[pallet::generate_deposit(pub(super) fn deposit_event)]
    pub enum Event<T: Config> {
        JobSubmitted { job_id: u64, subnet_id: SubnetId, model_id: u32, submitter: T::AccountId },
        JobStarted { job_id: u64 },
        PartialSubmitted { job_id: u64, node: T::AccountId, compute_units: u64 },
        JobCompleted { job_id: u64, output_hash: [u8; 32], participating_nodes: u32 },
        JobFailed { job_id: u64 },
    }

    #[pallet::error]
    pub enum Error<T> {
        JobNotFound,
        JobNotPending,
        NotSubnetNode,
        ModelNotOnSubnet,
        MainChainJobForbidden,
        DeadlinePassed,
        AlreadyContributed,
        InsufficientFee,
        QuorumNotMet,
        NotModelHost,
        SubnetNotFound,
        ModelNotFound,
    }

    #[pallet::call]
    impl<T: Config> Pallet<T> {
        #[pallet::weight(<T as Config>::WeightInfo::submit_job())]
        pub fn submit_job(
            origin: OriginFor<T>,
            subnet_id: SubnetId,
            model_id: u32,
            input_hash: [u8; 32],
            fee: BalanceOf<T>,
            deadline_blocks: u32,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(subnet_id != 0, Error::<T>::MainChainJobForbidden);
            ensure!(pallet_subnets::Subnets::<T>::contains_key(subnet_id), Error::<T>::SubnetNotFound);
            let subnet = pallet_subnets::Subnets::<T>::get(subnet_id).ok_or(Error::<T>::SubnetNotFound)?;
            ensure!(subnet.active, Error::<T>::SubnetNotFound);
            ensure!(pallet_ai_models::Models::<T>::contains_key(subnet_id, model_id), Error::<T>::ModelNotFound);

            // transfer fee (SNT) - escrow handling simplified for compile; wire to assets in v2
            let _ = fee;

            let now = frame_system::Pallet::<T>::block_number();
            let deadline = now.saturating_add(deadline_blocks.into());
            let jid = NextJobId::<T>::get().unwrap_or(1);
            let job = Job {
                submitter: who.clone(),
                subnet_id,
                model_id,
                input_hash,
                fee_paid: fee,
                status: JobStatus::Pending,
                created_at: now,
                deadline,
            };
            Jobs::<T>::insert(jid, job);
            NextJobId::<T>::put(jid.saturating_add(1));
            SubnetJobs::<T>::try_mutate(subnet_id, |maybe| {
                let list = maybe.get_or_insert_with(|| BoundedVec::default());
                let _ = list.try_push(jid);
                Ok::<(), DispatchError>(())
            })?;
            // schedule
            let hosts: BoundedVec<T::AccountId, ConstU32<100>> = BoundedVec::default();
            let _ = pallet_compute::Pallet::<T>::schedule_job(
                frame_system::RawOrigin::Root.into(),
                jid,
                subnet_id,
                hosts,
            );
            // decrypt model files for use
            let _ = pallet_subnets::Pallet::<T>::decrypt_for_use(
                frame_system::RawOrigin::Root.into(),
                subnet_id,
                0u64,
            );
            // record tx in subnet
            pallet_subnets::Pallet::<T>::record_transaction(subnet_id, input_hash);
            Self::deposit_event(Event::JobSubmitted { job_id: jid, subnet_id, model_id, submitter: who });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::start_job())]
        pub fn start_job(origin: OriginFor<T>, job_id: u64) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let mut job = Jobs::<T>::get(job_id).ok_or(Error::<T>::JobNotFound)?;
            ensure!(job.status == JobStatus::Pending, Error::<T>::JobNotPending);
            ensure!(pallet_nodes::Nodes::<T>::contains_key(&who), Error::<T>::NotSubnetNode);
            job.status = JobStatus::Running;
            Jobs::<T>::insert(job_id, job);
            Self::deposit_event(Event::JobStarted { job_id });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::submit_partial())]
        pub fn submit_partial(
            origin: OriginFor<T>,
            job_id: u64,
            partial_output_hash: [u8; 32],
            compute_units: u64,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let job = Jobs::<T>::get(job_id).ok_or(Error::<T>::JobNotFound)?;
            ensure!(pallet_nodes::Nodes::<T>::contains_key(&who), Error::<T>::NotSubnetNode);
            ensure!(!NodeContributions::<T>::contains_key(job_id, &who), Error::<T>::AlreadyContributed);

            let contrib = Contribution {
                node: who.clone(),
                partial_output_hash,
                compute_units,
                submitted_at: frame_system::Pallet::<T>::block_number().saturated_into::<u64>(),
            };
            NodeContributions::<T>::insert(job_id, &who, contrib);
            Self::deposit_event(Event::PartialSubmitted { job_id, node: who, compute_units });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::finalize_job())]
        pub fn finalize_job(origin: OriginFor<T>, job_id: u64, output_hash: [u8; 32]) -> DispatchResult {
            let _ = ensure_signed(origin)?;
            let mut job = Jobs::<T>::get(job_id).ok_or(Error::<T>::JobNotFound)?;
            ensure!(job.status == JobStatus::Running || job.status == JobStatus::Pending, Error::<T>::JobNotPending);

            // count contributions
            let mut participating: u32 = 0;
            let mut total_units: u64 = 0;
            for (_node, c) in NodeContributions::<T>::iter_prefix(job_id) {
                participating = participating.saturating_add(1);
                total_units = total_units.saturating_add(c.compute_units);
            }
            ensure!(participating > 0, Error::<T>::QuorumNotMet);

            job.status = JobStatus::Completed;
            Jobs::<T>::insert(job_id, job.clone());

            let result = JobResult {
                output_hash,
                completed_at: frame_system::Pallet::<T>::block_number().saturated_into::<u64>(),
                participating_nodes: participating,
            };
            JobResults::<T>::insert(job_id, result);

            Self::deposit_event(Event::JobCompleted { job_id, output_hash, participating_nodes: participating });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::fail_job())]
        pub fn fail_job(origin: OriginFor<T>, job_id: u64) -> DispatchResult {
            let _ = ensure_signed(origin)?;
            let mut job = Jobs::<T>::get(job_id).ok_or(Error::<T>::JobNotFound)?;
            job.status = JobStatus::Failed;
            Jobs::<T>::insert(job_id, job);
            Self::deposit_event(Event::JobFailed { job_id });
            Ok(())
        }
    }

    pub trait WeightInfo {
        fn submit_job() -> Weight;
        fn start_job() -> Weight;
        fn submit_partial() -> Weight;
        fn finalize_job() -> Weight;
        fn fail_job() -> Weight;
    }

    impl WeightInfo for () {
        fn submit_job() -> Weight { Weight::from_parts(10_000, 0) }
        fn start_job() -> Weight { Weight::from_parts(10_000, 0) }
        fn submit_partial() -> Weight { Weight::from_parts(10_000, 0) }
        fn finalize_job() -> Weight { Weight::from_parts(10_000, 0) }
        fn fail_job() -> Weight { Weight::from_parts(10_000, 0) }
    }
}