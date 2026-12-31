# frozen_string_literal: true

require "minitest/autorun"
require "ostruct"

# Exercise provisioning without a Discourse installation.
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
        required = %i[openid_connect_discovery_document openid_connect_client_id openid_connect_client_secret
                      fullmag_orcid_enabled fullmag_orcid_sandbox_mode]
        raise "Missing OIDC configuration" unless required.all? { |setting| values.key?(setting) }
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

class CategorySetting
  attr_accessor :topic_posting_review_mode
  def save! = true
end

class Category
  attr_accessor :name, :slug, :color, :text_color, :position, :description, :topic_template, :category_setting
  attr_reader :custom_fields
  class << self
    attr_accessor :created

    def find_by(slug:, parent_category_id:)
      raise "Expected top-level category" unless parent_category_id.nil?

      created.find { |category| category.slug == slug }
    end
  end

  def initialize(name:, slug:, user:)
    @name, @slug = name, slug
    @custom_fields = {}
    @category_setting = CategorySetting.new
    self.class.created << self
  end

  def id = self.class.created.index(self) + 1
  def persisted? = true
  def changed? = false
  def set_permissions(value) = @permissions = value
  def save! = true
  def save_custom_fields(*) = true
end

class EmbeddableHost
  class << self
    attr_accessor :host_record

    def find_by(host:) = host_record
    def find_or_initialize_by(host:) = self.host_record ||= new
  end

  attr_accessor :allowed_paths, :category_id
  def save! = true
  def destroy! = self.class.host_record = nil
end

class TestForumProvision < Minitest::Test
  def setup
    SiteSetting.reset
    Discourse.providers = ["oidc"]
    Category.created = []
    EmbeddableHost.host_record = nil
  end

  def provision(ai: false, embed: false)
    keys = %w[ORCID_ENV ORCID_CLIENT_ID ORCID_CLIENT_SECRET FULLMAG_FORUM_MANIFEST
              REQUIRE_TUTORIAL_APPROVAL ENABLE_DOCS_EMBED ENABLE_AI_MODERATION]
    saved = keys.to_h { |key| [key, ENV[key]] }
    ENV["ORCID_ENV"] = "production"
    ENV["ORCID_CLIENT_ID"] = "test-client"
    ENV["ORCID_CLIENT_SECRET"] = "test-secret"
    ENV["FULLMAG_FORUM_MANIFEST"] = File.expand_path("../config/forum-manifest.json", __dir__)
    ENV["REQUIRE_TUTORIAL_APPROVAL"] = "true"
    ENV["ENABLE_DOCS_EMBED"] = embed.to_s
    ENV["ENABLE_AI_MODERATION"] = ai.to_s
    capture_io { load File.expand_path("../scripts/provision.rb", __dir__) }
  ensure
    saved&.each { |key, value| value.nil? ? ENV.delete(key) : ENV[key] = value }
  end

  def test_enables_oidc_before_disabling_local_login
    output, = provision
    keys = SiteSetting.writes.map(&:first)
    assert_operator keys.index(:openid_connect_client_secret), :<, keys.index(:openid_connect_enabled)
    assert_operator keys.index(:openid_connect_enabled), :<, keys.index(:enable_local_logins)
    assert_equal false, SiteSetting.values[:enable_local_logins]
    assert_equal true, SiteSetting.values[:openid_connect_enabled]
    refute_includes output, "test-secret"
  end

  def test_missing_required_oidc_setting_preserves_local_login
    SiteSetting.missing = [:openid_connect_client_secret]
    assert_raises(RuntimeError) { provision }
    assert_equal true, SiteSetting.values[:enable_local_logins]
    assert_empty SiteSetting.writes
  end

  def test_unexpected_provider_preserves_local_login
    Discourse.providers = ["oidc", "other"]
    assert_raises(RuntimeError) { provision }
    assert_equal true, SiteSetting.values[:enable_local_logins]
  end

  def test_optional_ai_and_embed_can_be_enabled_and_disabled
    provision(ai: true, embed: true)
    assert_equal true, SiteSetting.values[:discourse_ai_enabled]
    refute_nil EmbeddableHost.host_record
    provision
    assert_equal false, SiteSetting.values[:discourse_ai_enabled]
    assert_nil EmbeddableHost.host_record
  end

  def test_tutorial_approval_and_solved_use_category_settings
    provision
    tutorial = Category.created.find { |category| category.slug == "tutorials" }
    questions = Category.created.find { |category| category.slug == "questions" }
    assert_equal "everyone", tutorial.category_setting.topic_posting_review_mode
    assert_equal "no_one", questions.category_setting.topic_posting_review_mode
    assert_equal "true", questions.custom_fields["enable_accepted_answers"]
    provision
    assert_equal 5, Category.created.size
  end
end
