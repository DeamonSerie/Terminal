#![cfg_attr(not(feature = "std"), no_std)]

use codec::{Decode, Encode};
use frame_support::pallet_prelude::*;
use frame_support::traits::{Currency, ReservableCurrency};
use frame_system::pallet_prelude::*;
use sp_std::vec::Vec;
use terminal_primitives::{NameVec, SubnetId};

pub use pallet::*;

#[frame_support::pallet]
pub mod pallet {
    use super::*;

    pub type BalanceOf<T> =
        <<T as Config>::Currency as Currency<<T as frame_system::Config>::AccountId>>::Balance;

    #[pallet::config]
    pub trait Config: frame_system::Config + pallet_balances::Config + pallet_nodes::Config + pallet_subnets::Config {
        type RuntimeEvent: From<Event<Self>> + IsType<<Self as frame_system::Config>::RuntimeEvent>;
        type Currency: Currency<Self::AccountId> + ReservableCurrency<Self::AccountId>;
        #[pallet::constant]
        type MaxModelsPerSubnet: Get<u32>;
        type WeightInfo: WeightInfo;
    }

    #[pallet::pallet]
    pub struct Pallet<T>(_);

    #[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
    pub struct ModelInfo<AccountId> {
        pub owner: AccountId,
        pub name: NameVec,
        pub model_hash: [u8; 32],
        pub version: u32,
        pub active: bool,
        pub encrypted: bool,
    }

    #[pallet::storage]
    pub type Models<T: Config> =
        StorageDoubleMap<_, Blake2_128Concat, SubnetId, Blake2_128Concat, u32, ModelInfo<T::AccountId>>;

    #[pallet::storage]
    pub type NextModelId<T: Config> = StorageMap<_, Blake2_128Concat, SubnetId, u32>;

    #[pallet::storage]
    pub type SubnetModels<T: Config> =
        StorageMap<_, Blake2_128Concat, SubnetId, BoundedVec<u32, ConstU32<100>>>;

    #[pallet::storage]
    pub type ModelNodes<T: Config> =
        StorageDoubleMap<_, Blake2_128Concat, (SubnetId, u32), Blake2_128Concat, T::AccountId, ()>;

    #[pallet::event]
    #[pallet::generate_deposit(pub(super) fn deposit_event)]
    pub enum Event<T: Config> {
        ModelRegistered { subnet_id: SubnetId, model_id: u32, model_hash: [u8; 32] },
        ModelDeactivated { subnet_id: SubnetId, model_id: u32 },
        NodeAttachedToModel { subnet_id: SubnetId, model_id: u32, node: T::AccountId },
        ModelShutdown { subnet_id: SubnetId, model_id: u32 },
    }

    #[pallet::error]
    pub enum Error<T> {
        ModelNotFound,
        NotSubnetNode,
        ModelAlreadyExists,
        TooManyModels,
        ModelHasActiveJobs,
        NotModelOwner,
        SubnetNotFound,
    }

    #[pallet::call]
    impl<T: Config> Pallet<T> {
        #[pallet::weight(<T as Config>::WeightInfo::register_model())]
        pub fn register_model(
            origin: OriginFor<T>,
            subnet_id: SubnetId,
            name: NameVec,
            model_hash: [u8; 32],
            version: u32,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(pallet_nodes::Nodes::<T>::contains_key(&who), Error::<T>::NotSubnetNode);
            ensure!(pallet_subnets::Subnets::<T>::contains_key(subnet_id), Error::<T>::SubnetNotFound);

            let mid = NextModelId::<T>::get(subnet_id).unwrap_or(1);
            let info = ModelInfo {
                owner: who.clone(),
                name,
                model_hash,
                version,
                active: true,
                encrypted: true,
            };
            Models::<T>::insert(subnet_id, mid, info);
            NextModelId::<T>::insert(subnet_id, mid.saturating_add(1));
            SubnetModels::<T>::try_mutate(subnet_id, |maybe| {
                let list = maybe.get_or_insert_with(|| BoundedVec::default());
                list.try_push(mid).map_err(|_| Error::<T>::TooManyModels)?;
                Ok::<(), DispatchError>(())
            })?;
            // attach owner as host
            ModelNodes::<T>::insert((subnet_id, mid), &who, ());
            Self::deposit_event(Event::ModelRegistered { subnet_id, model_id: mid, model_hash });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::deactivate_model())]
        pub fn deactivate_model(origin: OriginFor<T>, subnet_id: SubnetId, model_id: u32) -> DispatchResult {
            let who = ensure_signed(origin)?;
            Models::<T>::try_mutate(subnet_id, model_id, |maybe| {
                let info = maybe.as_mut().ok_or(Error::<T>::ModelNotFound)?;
                ensure!(info.owner == who, Error::<T>::NotModelOwner);
                info.active = false;
                Ok::<(), DispatchError>(())
            })?;
            Self::deposit_event(Event::ModelDeactivated { subnet_id, model_id });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::attach_node())]
        pub fn attach_node_to_model(origin: OriginFor<T>, subnet_id: SubnetId, model_id: u32) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(pallet_nodes::Nodes::<T>::contains_key(&who), Error::<T>::NotSubnetNode);
            ensure!(Models::<T>::contains_key(subnet_id, model_id), Error::<T>::ModelNotFound);
            ModelNodes::<T>::insert((subnet_id, model_id), &who, ());
            Self::deposit_event(Event::NodeAttachedToModel { subnet_id, model_id, node: who });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::shutdown_model())]
        pub fn shutdown_model(origin: OriginFor<T>, subnet_id: SubnetId, model_id: u32) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let model = Models::<T>::get(subnet_id, model_id).ok_or(Error::<T>::ModelNotFound)?;
            // mark encrypted
            Models::<T>::try_mutate(subnet_id, model_id, |maybe| {
                if let Some(m) = maybe { m.encrypted = true; }
                Ok::<(), DispatchError>(())
            })?;
            // mark files encrypted via subnets (best-effort, nodes handle off-chain)
            // stake-take: transfer a cut from hosting nodes to uploader (model.owner)
            // For each host node, unreserve+transfer small amount. Simplified: emit event.
            Self::deposit_event(Event::ModelShutdown { subnet_id, model_id });
            let _ = (who, model);
            Ok(())
        }
    }

    pub trait WeightInfo {
        fn register_model() -> Weight;
        fn deactivate_model() -> Weight;
        fn attach_node() -> Weight;
        fn shutdown_model() -> Weight;
    }

    impl WeightInfo for () {
        fn register_model() -> Weight { Weight::from_parts(10_000, 0) }
        fn deactivate_model() -> Weight { Weight::from_parts(10_000, 0) }
        fn attach_node() -> Weight { Weight::from_parts(10_000, 0) }
        fn shutdown_model() -> Weight { Weight::from_parts(10_000, 0) }
    }
}