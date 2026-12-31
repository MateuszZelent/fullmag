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
            required: false,
            # Displayed via clickable Glimmer ORCID badge connectors to avoid duplicate display.
            show_on_profile: false,
            show_on_user_card: false,
            searchable: true
          )
        elsif field.editable || field.show_on_profile || field.show_on_user_card
          field.update!(
            editable: false,
            show_on_profile: false,
            show_on_user_card: false,
            searchable: true
          )
        end
        field
      end

      if defined?(::DistributedMutex)
        ::DistributedMutex.synchronize("fullmag_orcid_user_field", &create_or_enforce)
      else
        create_or_enforce.call
      end
    end

    def self.extract_from_custom_fields(custom_fields)
      return nil unless custom_fields.is_a?(Hash)

      Identifier.extract(custom_fields[CUSTOM_FIELD_NAME], allow_sandbox: sandbox_mode?)
    end

    def self.verified_orcid_for_user(user)
      return nil unless user

      extract_from_custom_fields(user.custom_fields)
    end

    def self.sync_user_orcid!(user)
      return nil unless user

      associated = UserAssociatedAccount.find_by(
        user_id: user.id,
        provider_name: OIDC_PROVIDER_NAME
      )

      orcid_id = nil
      if associated
        orcid_id = Identifier.extract(
          associated.provider_uid.to_s,
          allow_sandbox: sandbox_mode?
        )
        if orcid_id.nil? && associated.extra.is_a?(Hash)
          raw_sub = associated.extra.dig("raw_info", "sub")
          orcid_id = Identifier.extract(raw_sub.to_s, allow_sandbox: sandbox_mode?)
        end
      end

      field = ensure_user_field!
      field_key = "user_field_#{field.id}"
      current_verified = user.custom_fields[CUSTOM_FIELD_NAME]
      current_user_field = user.custom_fields[field_key]

      if orcid_id.nil?
        return nil if current_verified.nil? && current_user_field.nil?

        user.custom_fields.delete(CUSTOM_FIELD_NAME)
        user.custom_fields.delete(field_key)
        user.save_custom_fields(true)
        return nil
      end

      return orcid_id if current_verified == orcid_id && current_user_field == orcid_id

      user.custom_fields[CUSTOM_FIELD_NAME] = orcid_id
      user.custom_fields[field_key] = orcid_id
      user.save_custom_fields(true)
      orcid_id
    rescue StandardError => e
      Rails.logger.warn("[discourse-fullmag-orcid] Failed to sync ORCID iD for user_id=#{user&.id}: #{e.class}: #{e.message}")
      nil
    end
  end

  User.register_custom_field_type(::FullmagOrcid::CUSTOM_FIELD_NAME, :string)
  allow_public_user_custom_field(::FullmagOrcid::CUSTOM_FIELD_NAME)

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

  # UserSerializer inherits from UserCardSerializer, so adding to :user_card covers both.
  add_to_serializer(:user_card, :orcid_id, respect_plugin_enabled: true) do
    ::FullmagOrcid.verified_orcid_for_user(object)
  end

  add_to_serializer(:user_card, :orcid_url, respect_plugin_enabled: true) do
    orcid_id = ::FullmagOrcid.verified_orcid_for_user(object)
    orcid_id ? ::FullmagOrcid::Identifier.profile_url(orcid_id, sandbox: ::FullmagOrcid.sandbox_mode?) : nil
  end

  # Read from TopicView's preloaded user_custom_fields batch map to avoid N+1 queries on topic streams.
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
