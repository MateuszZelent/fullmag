# frozen_string_literal: true

# name: discourse-fullmag-orcid
# about: Verifies ORCID OIDC identifiers, stores them in a read-only profile field, and displays ORCID badges across FullMag Forum.
# version: 0.1.0
# authors: FullMag Contributors
# url: https://github.com/MateuszZelent/fullmag

enabled_site_setting :fullmag_orcid_enabled

register_asset "stylesheets/fullmag-orcid.scss"

require_relative "lib/fullmag_orcid/identifier"

after_initialize do
  module ::FullmagOrcid
    CUSTOM_FIELD_NAME = "fullmag_verified_orcid_id"
    ISSUER_FIELD_NAME = "fullmag_verified_orcid_issuer"
    USER_FIELD_NAME = "ORCID iD"
    OIDC_PROVIDER_NAME = "oidc"

    def self.sandbox_mode?
      SiteSetting.fullmag_orcid_sandbox_mode
    end

    def self.ensure_user_field!
      field = UserField.find_by(name: USER_FIELD_NAME)
      if field.nil?
        field = UserField.create!(
          name: USER_FIELD_NAME,
          description: "Verified ORCID researcher identifier populated automatically on ORCID sign-in.",
          field_type: "text",
          editable: false,
          show_on_signup: false,
          show_on_profile: true,
          show_on_user_card: true,
          searchable: true
        )
      elsif field.editable || field.show_on_signup || !field.show_on_profile || !field.show_on_user_card
        # Keep the field read-only, hidden at signup, and visible on profiles and cards.
        field.update!(editable: false, show_on_signup: false, show_on_profile: true, show_on_user_card: true)
      end
      field
    end

    def self.trusted_issuer
      return nil unless SiteSetting.fullmag_orcid_enabled && SiteSetting.openid_connect_enabled

      issuer = sandbox_mode? ? "https://sandbox.orcid.org" : "https://orcid.org"
      issuer if SiteSetting.openid_connect_discovery_document == "#{issuer}/.well-known/openid-configuration"
    end

    def self.verified_orcid_for_user(user)
      issuer = trusted_issuer
      return nil unless user && issuer && user.custom_fields[ISSUER_FIELD_NAME] == issuer

      raw = user.custom_fields[CUSTOM_FIELD_NAME]
      Identifier.extract(raw, allow_sandbox: sandbox_mode?)
    end

    def self.sync_user_orcid!(user)
      # An arbitrary OIDC subject is not proof of an ORCID identity.
      issuer = trusted_issuer
      return nil unless user && issuer

      associated = UserAssociatedAccount.find_by(
        user_id: user.id,
        provider_name: OIDC_PROVIDER_NAME
      )
      return nil unless associated

      # Discourse stores the validated OIDC token claims in the association's extra data.
      # Old associations may have been created with a different OIDC issuer.
      claims = associated.extra["id_token_info"] if associated.extra.is_a?(Hash)
      return nil unless claims.is_a?(Hash) && claims["iss"] == issuer &&
        claims["sub"] == associated.provider_uid

      orcid_id = Identifier.extract(claims["sub"], allow_sandbox: sandbox_mode?)
      return nil unless orcid_id

      field = ensure_user_field!
      user.custom_fields[CUSTOM_FIELD_NAME] = orcid_id
      user.custom_fields[ISSUER_FIELD_NAME] = issuer
      user.custom_fields["user_field_#{field.id}"] = orcid_id
      user.save_custom_fields(true)
      orcid_id
    rescue StandardError => e
      Rails.logger.warn("[discourse-fullmag-orcid] Failed to sync ORCID iD for user_id=#{user&.id}: #{e.class}: #{e.message}")
      nil
    end
  end

  User.register_custom_field_type(::FullmagOrcid::CUSTOM_FIELD_NAME, :string)
  User.register_custom_field_type(::FullmagOrcid::ISSUER_FIELD_NAME, :string)
  allow_public_user_custom_field(::FullmagOrcid::CUSTOM_FIELD_NAME)

  on(:user_created) do |user|
    ::FullmagOrcid.sync_user_orcid!(user)
  end

  on(:user_logged_in) do |user|
    ::FullmagOrcid.sync_user_orcid!(user)
  end

  reloadable_patch do
    UserAssociatedAccount.class_eval do
      after_commit :fullmag_sync_orcid_field, on: %i[create update]

      private

      def fullmag_sync_orcid_field
        return unless provider_name == ::FullmagOrcid::OIDC_PROVIDER_NAME
        return unless user

        ::FullmagOrcid.sync_user_orcid!(user)
      end
    end
  end

  add_to_serializer(:user, :orcid_id, respect_plugin_enabled: true) do
    ::FullmagOrcid.verified_orcid_for_user(object)
  end

  add_to_serializer(:user, :orcid_url, respect_plugin_enabled: true) do
    orcid_id = ::FullmagOrcid.verified_orcid_for_user(object)
    orcid_id ? ::FullmagOrcid::Identifier.profile_url(orcid_id, sandbox: ::FullmagOrcid.sandbox_mode?) : nil
  end

  add_to_serializer(:user_card, :orcid_id, respect_plugin_enabled: true) do
    ::FullmagOrcid.verified_orcid_for_user(object)
  end

  add_to_serializer(:user_card, :orcid_url, respect_plugin_enabled: true) do
    orcid_id = ::FullmagOrcid.verified_orcid_for_user(object)
    orcid_id ? ::FullmagOrcid::Identifier.profile_url(orcid_id, sandbox: ::FullmagOrcid.sandbox_mode?) : nil
  end

  add_to_serializer(:post, :user_orcid_id, respect_plugin_enabled: true) do
    ::FullmagOrcid.verified_orcid_for_user(object.user)
  end

  add_to_serializer(:post, :user_orcid_url, respect_plugin_enabled: true) do
    orcid_id = ::FullmagOrcid.verified_orcid_for_user(object.user)
    orcid_id ? ::FullmagOrcid::Identifier.profile_url(orcid_id, sandbox: ::FullmagOrcid.sandbox_mode?) : nil
  end
end
