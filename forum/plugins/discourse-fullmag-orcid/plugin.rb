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
      create_or_enforce = lambda do
        field = UserField.find_by(name: USER_FIELD_NAME)
        if field.nil?
          field = UserField.create!(
            name: USER_FIELD_NAME,
            description: "Verified ORCID researcher identifier populated automatically on ORCID sign-in.",
            field_type: "text",
            editable: false,
            show_on_signup: false,
            # The Glimmer badge displays the identifier on profiles and cards.
            show_on_profile: false,
            show_on_user_card: false,
            searchable: true
          )
        elsif field.editable || field.show_on_signup || field.show_on_profile || field.show_on_user_card || !field.searchable
          field.update!(
            editable: false,
            show_on_signup: false,
            show_on_profile: false,
            show_on_user_card: false,
            searchable: true
          )
        end
        field
      end

      ::DistributedMutex.synchronize("fullmag_orcid_user_field", &create_or_enforce)
    end

    def self.trusted_issuer
      return nil unless SiteSetting.fullmag_orcid_enabled && SiteSetting.openid_connect_enabled

      issuer = sandbox_mode? ? "https://sandbox.orcid.org" : "https://orcid.org"
      issuer if SiteSetting.openid_connect_discovery_document == "#{issuer}/.well-known/openid-configuration"
    end

    def self.extract_from_custom_fields(custom_fields)
      issuer = trusted_issuer
      return nil unless issuer && custom_fields.is_a?(Hash) && custom_fields[ISSUER_FIELD_NAME] == issuer

      Identifier.extract(custom_fields[CUSTOM_FIELD_NAME], allow_sandbox: sandbox_mode?)
    end

    def self.verified_orcid_for_user(user)
      extract_from_custom_fields(user.custom_fields) if user
    end

    def self.clear_user_orcid!(user)
      return unless user.custom_fields[CUSTOM_FIELD_NAME] || user.custom_fields[ISSUER_FIELD_NAME]

      field = UserField.find_by(name: USER_FIELD_NAME)
      user.custom_fields.delete(CUSTOM_FIELD_NAME)
      user.custom_fields.delete(ISSUER_FIELD_NAME)
      user.custom_fields.delete("user_field_#{field.id}") if field
      user.save_custom_fields(true)
    end

    def self.sync_user_orcid!(user)
      # An arbitrary OIDC subject is not proof of an ORCID identity.
      issuer = trusted_issuer
      return nil unless user && issuer

      associated = UserAssociatedAccount.find_by(user_id: user.id, provider_name: OIDC_PROVIDER_NAME)
      # Discourse stores the validated OIDC token claims in the association's extra data.
      claims = associated.extra["id_token_info"] if associated&.extra.is_a?(Hash)
      if !claims.is_a?(Hash) || claims["iss"] != issuer || claims["sub"] != associated.provider_uid
        clear_user_orcid!(user)
        return nil
      end

      orcid_id = Identifier.extract(claims["sub"], allow_sandbox: sandbox_mode?)
      unless orcid_id
        clear_user_orcid!(user)
        return nil
      end

      field = ensure_user_field!
      field_key = "user_field_#{field.id}"
      return orcid_id if user.custom_fields[CUSTOM_FIELD_NAME] == orcid_id &&
        user.custom_fields[ISSUER_FIELD_NAME] == issuer && user.custom_fields[field_key] == orcid_id

      user.custom_fields[CUSTOM_FIELD_NAME] = orcid_id
      user.custom_fields[ISSUER_FIELD_NAME] = issuer
      user.custom_fields[field_key] = orcid_id
      user.save_custom_fields(true)
      orcid_id
    rescue StandardError => e
      Rails.logger.warn("[discourse-fullmag-orcid] Failed to sync ORCID iD for user_id=#{user&.id}: #{e.class}: #{e.message}")
      nil
    end
  end

  User.register_custom_field_type(::FullmagOrcid::CUSTOM_FIELD_NAME, :string)
  User.register_custom_field_type(::FullmagOrcid::ISSUER_FIELD_NAME, :string)
  # Both values are public identity metadata and must be preloaded for topic streams.
  allow_public_user_custom_field(::FullmagOrcid::CUSTOM_FIELD_NAME)
  allow_public_user_custom_field(::FullmagOrcid::ISSUER_FIELD_NAME)

  on(:user_created) do |user|
    ::FullmagOrcid.sync_user_orcid!(user)
  end

  on(:user_logged_in) do |user|
    ::FullmagOrcid.sync_user_orcid!(user)
  end

  reloadable_patch do
    UserAssociatedAccount.class_eval do
      after_commit :fullmag_sync_orcid_field, on: %i[create update destroy]

      private

      def fullmag_sync_orcid_field
        return unless provider_name == ::FullmagOrcid::OIDC_PROVIDER_NAME

        target_user = user || User.find_by(id: user_id)
        return unless target_user

        ::FullmagOrcid.sync_user_orcid!(target_user)
      end
    end
  end

  # UserSerializer inherits from UserCardSerializer.
  add_to_serializer(:user_card, :orcid_id, respect_plugin_enabled: true) do
    ::FullmagOrcid.verified_orcid_for_user(object)
  end

  add_to_serializer(:user_card, :orcid_url, respect_plugin_enabled: true) do
    orcid_id = ::FullmagOrcid.verified_orcid_for_user(object)
    orcid_id ? ::FullmagOrcid::Identifier.profile_url(orcid_id, sandbox: ::FullmagOrcid.sandbox_mode?) : nil
  end

  # TopicView batches public user custom fields for the post stream.
  add_to_serializer(:post, :user_orcid_id, respect_plugin_enabled: true) do
    topic_fields = @topic_view&.user_custom_fields
    if topic_fields.is_a?(Hash)
      ::FullmagOrcid.extract_from_custom_fields(topic_fields[object.user_id])
    else
      ::FullmagOrcid.verified_orcid_for_user(object.user)
    end
  end

  add_to_serializer(:post, :user_orcid_url, respect_plugin_enabled: true) do
    topic_fields = @topic_view&.user_custom_fields
    orcid_id =
      if topic_fields.is_a?(Hash)
        ::FullmagOrcid.extract_from_custom_fields(topic_fields[object.user_id])
      else
        ::FullmagOrcid.verified_orcid_for_user(object.user)
      end
    orcid_id ? ::FullmagOrcid::Identifier.profile_url(orcid_id, sandbox: ::FullmagOrcid.sandbox_mode?) : nil
  end
end
