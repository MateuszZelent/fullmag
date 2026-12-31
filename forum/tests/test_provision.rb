# frozen_string_literal: true

require "minitest/autorun"
require "ostruct"

# Simulate the Discourse setting validator without requiring a running forum.
class SiteSetting
  class << self
    attr_accessor :values, :missing, :writes

    def reset
      self.values = { enable_local_logins: true, enable_local_logins_via_email: true }
      self.missing = []
      self.writes = []
    end

    def respond_to_missing?(name, include_private = false)
      !missing.include?(name.to_s.delete_suffix("=").to_sym) || super
    end

    def method_missing(name, *args)
      key = name.to_s.delete_suffix("=").to_sym
      return super if missing.include?(key)
      return values[key] unless name.to_s.end_with?("=")

      value = args.fetch(0)
      if key == :openid_connect_enabled && value
        required = %i[openid_connect_discovery_document openid_connect_client_id openid_connect_client_secret]
        raise "Missing OIDC credentials" unless required.all? { |setting| values[setting] }
      end
      if key == :enable_local_logins && !value
        raise "OIDC is not enabled" unless values[:openid_connect_enabled]
      end
      writes << [key, value]
      values[key] = value
    end
  end
end

class Discourse
  class << self
    attr_accessor :providers

    def system_user = Object.new
    def enabled_authenticators = providers.map { |name| OpenStruct.new(name: name) }
  end
end

module FullmagOrcid
  def self.ensure_user_field! = OpenStruct.new(id: 1, name: "ORCID iD")
end

class Category
  attr_accessor :name, :slug, :color, :text_color, :position, :description, :topic_template, :category_setting
  attr_reader :custom_fields
  class << self
    attr_accessor :created
    def find_by(**) = nil
  end

  def initialize(name:, slug:, user:)
    @name, @slug = name, slug
    @custom_fields = {}
    @category_setting = OpenStruct.new
    def @category_setting.save! = true
    self.class.created << self
  end

  def set_permissions(value) = @permissions = value
  def save! = true
  def save_custom_fields(*) = true
end

class TestForumProvision < Minitest::Test
  def setup
    SiteSetting.reset
    Discourse.providers = ["oidc"]
    Category.created = []
  end

  def provision
    keys = %w[ORCID_ENV ORCID_CLIENT_ID ORCID_CLIENT_SECRET FULLMAG_FORUM_MANIFEST REQUIRE_TUTORIAL_APPROVAL ENABLE_DOCS_EMBED]
    saved = keys.to_h { |key| [key, ENV[key]] }
    ENV["ORCID_ENV"] = "production"
    ENV["ORCID_CLIENT_ID"] = "test-client"
    ENV["ORCID_CLIENT_SECRET"] = "test-secret"
    ENV["FULLMAG_FORUM_MANIFEST"] = File.expand_path("../config/forum-manifest.json", __dir__)
    ENV["REQUIRE_TUTORIAL_APPROVAL"] = "true"
    ENV["ENABLE_DOCS_EMBED"] = "false"
    capture_io { load File.expand_path("../scripts/provision.rb", __dir__) }
  ensure
    saved&.each { |key, value| value.nil? ? ENV.delete(key) : ENV[key] = value }
  end

  def test_enables_oidc_before_disabling_local_login
    provision
    assert_equal false, SiteSetting.values[:enable_local_logins]
    assert_equal true, SiteSetting.values[:openid_connect_enabled]
  end

  def test_missing_required_oidc_setting_preserves_local_login
    SiteSetting.missing = [:openid_connect_client_secret]
    assert_raises(RuntimeError) { provision }
    assert_equal true, SiteSetting.values[:enable_local_logins]
  end

  def test_unexpected_provider_preserves_local_login
    Discourse.providers = ["oidc", "other"]
    assert_raises(RuntimeError) { provision }
    assert_equal true, SiteSetting.values[:enable_local_logins]
  end

  def test_tutorial_approval_uses_category_setting
    provision
    tutorial = Category.created.find { |category| category.slug == "tutorials" }
    assert_equal true, tutorial.category_setting.require_topic_approval
    refute tutorial.custom_fields.key?("require_topic_approval")
  end
end
