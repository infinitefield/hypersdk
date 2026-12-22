//! Convert a regular user account to a multi-sig account.

use clap::Parser;
use hypersdk::{
    Address,
    hypercore::{
        HttpClient,
        api::{Action, ConvertToMultiSigUser, SignersConfig},
    },
};

use crate::{SignerArgs, presign::PresignArgs, utils};

/// Convert a regular user to a multi-sig user.
///
/// This command converts a regular account to a multi-sig account by specifying
/// the authorized signers and the required signature threshold.
#[derive(Parser, derive_more::Deref)]
pub struct ToMultiSigCmd {
    #[deref]
    #[command(flatten)]
    common: SignerArgs,

    /// Authorized signer addresses (comma-separated)
    #[arg(long, required = true)]
    authorized_user: Vec<Address>,

    /// Signature threshold (number of signatures required)
    #[arg(long)]
    threshold: usize,

    #[command(flatten)]
    presign: PresignArgs,
}

impl ToMultiSigCmd {
    pub async fn run(self) -> anyhow::Result<()> {
        let signer = utils::find_signer(&self.common, None).await?;
        let client = HttpClient::new(self.chain);

        let log = |msg: std::fmt::Arguments<'_>| {
            if self.presign.is_enabled() {
                eprintln!("{msg}");
            } else {
                println!("{msg}");
            }
        };

        log(format_args!(
            "Converting user {} to multi-sig...",
            signer.address()
        ));
        log(format_args!("Authorized users: {:?}", self.authorized_user));
        log(format_args!("Threshold: {}", self.threshold));

        let chain = self.chain;
        let nonce = self.presign.nonce_or_now();
        let action = Action::ConvertToMultiSigUser(ConvertToMultiSigUser {
            signature_chain_id: chain.arbitrum_id().to_owned(),
            hyperliquid_chain: chain,
            signers: SignersConfig {
                authorized_users: self.authorized_user,
                threshold: self.threshold,
            },
            nonce,
        });
        let request = action.sign(&signer, nonce, None, None, chain).await?;

        if self.presign.is_enabled() {
            self.presign.emit(&request, chain)?;
            return Ok(());
        }

        client.send(request).await?.into_default()?;

        println!(
            "Successfully converted {} to multi-sig user",
            signer.address()
        );

        Ok(())
    }
}
