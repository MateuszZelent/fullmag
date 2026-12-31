# frozen_string_literal: true

require "minitest/autorun"
require "ostruct"

# Exercise the plugin callbacks and serializers with a small Discourse API stand-in.
class SiteSetting
  class << self
    attr_accessor :fullmag_orcid_enabled, :fullmag_orcid_sandbox_mode, :openid_connect_enabled,
                  :openid_connect_discovery_document
  end
end

class User
  def self.register_custom_field_type(*) = nil

  attr_reader :id, :custom_fields
  def initialize(id)
    @id = id
    @custom_fields = {}
  end

  def save_custom_fields(*) = true
end

class DistributedMutex
  def self.synchronize(*)
    yield
  end
end

class UserField
  attr_accessor :id, :editable, :show_on_signup, :show_on_profile, :show_on_user_card, :searchable
  class << self
    attr_accessor :field
    def find_by(**) = field
    def create!(**attributes)
      raise "Deprecated required attribute" if attributes.key?(:required)

      self.field = new
      field.id = 1
      field.update!(**attributes.slice(:editable, :show_on_signup, :show_on_profile, :show_on_user_card, :searchable))
      field
    end
  end

  def update!(**attributes)
    attributes.each { |key, value| public_send("#{key}=", value) }
  end
end

class UserAssociatedAccount
  class << self
    attr_accessor :account
    def find_by(user_id:, provider_name:)
      account if account && account.user_id == user_id && account.provider_name == provider_name
    end
  end
end

class PluginHarness
  attr_reader :events, :serializers
  def initialize
    @events = {}
    @serializers = {}
  end

  def enabled_site_setting(*) = nil
  def register_asset(*) = nil
  def allow_public_user_custom_field(*) = nil
  def after_initialize(&block) = instance_exec(&block)
  def reloadable_patch(&block) = nil
  def on(name, &block) = @events[name] = block
  def add_to_serializer(name, attribute, **, &block) = @serializers[[name, attribute]] = block

  def load_plugin
    path = File.expand_path("../plugins/discourse-fullmag-orcid/plugin.rb", __dir__)
    instance_eval(File.read(path), path)
  end
end

PLUGIN = PluginHarness.new
PLUGIN.load_plugin

class TestOrcidIntegration < Minitest::Test
  ID = "0000-0001-7843-611X"

  def setup
    SiteSetting.fullmag_orcid_enabled = true
    SiteSetting.fullmag_orcid_sandbox_mode = false
    SiteSetting.openid_connect_enabled = true
    SiteSetting.openid_connect_discovery_document = "https://orcid.org/.well-known/openid-configuration"
    UserField.field = nil
    @user = User.new(42)
    UserAssociatedAccount.account = OpenStruct.new(
      user_id: 42, provider_name: "oidc", provider_uid: ID, info: {},
      extra: { "id_token_info" => { "iss" => "https://orcid.org", "sub" => ID } }
    )
  end

  def serialize(name, attribute, object, topic_fields: nil)
    context = OpenStruct.new(object: object)
    context.instance_variable_set(:@topic_view, OpenStruct.new(user_custom_fields: topic_fields)) if topic_fields
    # UserSerializer inherits the UserCardSerializer attributes in Discourse.
    name = :user_card if name == :user
    context.instance_exec(&PLUGIN.serializers.fetch([name, attribute]))
  end

  def test_login_publishes_verified_id_and_url_to_profile_card_and_post
    PLUGIN.events.fetch(:user_logged_in).call(@user)
    assert_equal ID, @user.custom_fields["fullmag_verified_orcid_id"]
    assert_equal ID, @user.custom_fields["user_field_1"]
    refute UserField.field.editable
    refute UserField.field.show_on_signup
    refute UserField.field.show_on_profile
    refute UserField.field.show_on_user_card
    assert UserField.field.searchable
    %i[user user_card].each do |serializer|
      assert_equal ID, serialize(serializer, :orcid_id, @user)
      assert_equal "https://orcid.org/#{ID}", serialize(serializer, :orcid_url, @user)
    end
    post = OpenStruct.new(user: @user)
    assert_equal ID, serialize(:post, :user_orcid_id, post)
    assert_equal "https://orcid.org/#{ID}", serialize(:post, :user_orcid_url, post)
  end

  def test_other_oidc_issuer_cannot_create_a_verified_orcid
    SiteSetting.openid_connect_discovery_document = "https://identity.example/.well-known/openid-configuration"
    assert_nil FullmagOrcid.sync_user_orcid!(@user)
    assert_empty @user.custom_fields
    assert_nil serialize(:user, :orcid_id, @user)
  end

  def test_existing_oidc_account_from_another_issuer_cannot_be_marked_verified
    UserAssociatedAccount.account.extra["id_token_info"]["iss"] = "https://identity.example"
    assert_nil FullmagOrcid.sync_user_orcid!(@user)
    assert_empty @user.custom_fields
    UserAssociatedAccount.account.extra = {}
    assert_nil FullmagOrcid.sync_user_orcid!(@user)
  end

  def test_disabled_plugin_and_non_oidc_accounts_do_not_write
    SiteSetting.fullmag_orcid_enabled = false
    assert_nil FullmagOrcid.sync_user_orcid!(@user)
    SiteSetting.fullmag_orcid_enabled = true
    UserAssociatedAccount.account.provider_name = "other"
    assert_nil FullmagOrcid.sync_user_orcid!(@user)
    assert_empty @user.custom_fields
  end

  def test_existing_hidden_or_editable_field_is_repaired
    field = UserField.create!(editable: true, show_on_signup: true, show_on_profile: false, show_on_user_card: false)
    FullmagOrcid.ensure_user_field!
    refute field.editable
    refute field.show_on_signup
    refute field.show_on_profile
    refute field.show_on_user_card
    assert field.searchable
  end

  def test_preloaded_post_fields_require_matching_issuer
    post = OpenStruct.new(user_id: 42, user: nil)
    fields = { 42 => { "fullmag_verified_orcid_id" => ID, "fullmag_verified_orcid_issuer" => "https://orcid.org" } }
    assert_equal ID, serialize(:post, :user_orcid_id, post, topic_fields: fields)
    assert_equal "https://orcid.org/#{ID}", serialize(:post, :user_orcid_url, post, topic_fields: fields)
    fields[42]["fullmag_verified_orcid_issuer"] = "https://sandbox.orcid.org"
    assert_nil serialize(:post, :user_orcid_id, post, topic_fields: fields)
    assert_nil serialize(:post, :user_orcid_url, post, topic_fields: fields)
  end

  def test_removed_or_mismatched_association_clears_managed_fields
    assert_equal ID, FullmagOrcid.sync_user_orcid!(@user)
    UserAssociatedAccount.account = nil
    assert_nil FullmagOrcid.sync_user_orcid!(@user)
    assert_empty @user.custom_fields
    UserAssociatedAccount.account = OpenStruct.new(
      user_id: 42, provider_name: "oidc", provider_uid: ID,
      extra: { "id_token_info" => { "iss" => "https://orcid.org", "sub" => "0000-0002-1948-0652" } }
    )
    assert_nil FullmagOrcid.sync_user_orcid!(@user)
  end

  def test_sandbox_requires_matching_discovery_and_uses_sandbox_url
    SiteSetting.fullmag_orcid_sandbox_mode = true
    assert_nil FullmagOrcid.sync_user_orcid!(@user)
    SiteSetting.openid_connect_discovery_document = "https://sandbox.orcid.org/.well-known/openid-configuration"
    UserAssociatedAccount.account.extra["id_token_info"]["iss"] = "https://sandbox.orcid.org"
    assert_equal ID, FullmagOrcid.sync_user_orcid!(@user)
    assert_equal "https://sandbox.orcid.org/#{ID}", serialize(:user_card, :orcid_url, @user)
    SiteSetting.fullmag_orcid_sandbox_mode = false
    SiteSetting.openid_connect_discovery_document = "https://orcid.org/.well-known/openid-configuration"
    assert_nil serialize(:user_card, :orcid_id, @user)
    assert_nil serialize(:user_card, :orcid_url, @user)
  end
end
