# frozen_string_literal: true

# Idempotent Discourse provisioning script for FullMag Forum.
# From the trusted checkout, use the protected environment file:
#   sudo python3 -B forum/scripts/run_provision.py --env-file forum/.env

require "json"

MANIFEST_PATH = ENV.fetch("FULLMAG_FORUM_MANIFEST", "/shared/fullmag/config/forum-manifest.json")
PLACEHOLDER_MARKERS = %w[change-me changeme replace-me example.org example.com example.net].freeze
REDACTED_KEY_FRAGMENTS = %w[secret password token key].freeze

def env_bool(name, default: false)
  raw = ENV[name]
  return default if raw.nil? || raw.strip.empty?

  case raw.strip.downcase
  when "1", "true", "yes", "on" then true
  when "0", "false", "no", "off" then false
  else
    raise ArgumentError, "Invalid boolean for #{name}: #{raw.inspect}"
  end
end

def require_env!(name)
  value = ENV[name].to_s.strip
  lowered = value.downcase
  if value.empty? || lowered == "todo" || PLACEHOLDER_MARKERS.any? { |marker| lowered.include?(marker) }
    raise ArgumentError, "Required environment variable #{name} is missing or still a placeholder"
  end

  value
end

def redacted_value(key, value)
  key_s = key.to_s.downcase
  REDACTED_KEY_FRAGMENTS.any? { |frag| key_s.include?(frag) } ? "<redacted>" : value.inspect
end

def require_settings!(keys)
  missing = keys.reject { |key| SiteSetting.respond_to?(key) && SiteSetting.respond_to?("#{key}=") }
  raise "Required Discourse settings are unavailable: #{missing.join(', ')}" unless missing.empty?
end

def set_required!(key, value)
  unless SiteSetting.respond_to?("#{key}=")
    raise RuntimeError, "Required Discourse SiteSetting '#{key}' is missing in this build; aborting fail-closed"
  end

  SiteSetting.public_send("#{key}=", value)
  raise "Discourse did not retain setting #{key}" unless SiteSetting.public_send(key) == value
  puts "[setting] #{key} = #{redacted_value(key, value)}"
end

def set_optional(key, value)
  if SiteSetting.respond_to?("#{key}=")
    SiteSetting.public_send("#{key}=", value)
    puts "[setting] #{key} = #{redacted_value(key, value)}"
  else
    warn "[skip] Optional SiteSetting #{key} is not defined in this Discourse build"
  end
end

def apply_topic_approval!(category, require_approval)
  if category.respond_to?(:category_setting) &&
       defined?(::CategorySetting) &&
       ::CategorySetting.method_defined?(:topic_posting_review_mode=)
    setting = category.category_setting || category.build_category_setting
    setting.topic_posting_review_mode = require_approval ? "everyone" : "no_one"
    setting.save! if category.persisted?
  elsif category.respond_to?(:require_topic_approval=)
    category.require_topic_approval = require_approval
  elsif require_approval
    raise RuntimeError,
          "Cannot enforce topic approval on category '#{category.slug}': neither CategorySetting#topic_posting_review_mode= nor Category#require_topic_approval= is available"
  end
end

manifest = JSON.parse(File.read(MANIFEST_PATH))
orcid_cfg = manifest.fetch("orcid")
auth_cfg = manifest.fetch("auth_policy")

orcid_env = ENV.fetch("ORCID_ENV", "production").strip.downcase
unless %w[production sandbox].include?(orcid_env)
  raise ArgumentError, "ORCID_ENV must be 'production' or 'sandbox', got #{orcid_env.inspect}"
end

orcid_client_id = require_env!("ORCID_CLIENT_ID")
orcid_client_secret = require_env!("ORCID_CLIENT_SECRET")
discovery_url =
  if orcid_env == "sandbox"
    orcid_cfg.fetch("sandbox_discovery_url")
  else
    orcid_cfg.fetch("production_discovery_url")
  end

# Validate the authentication contract before changing any settings.
required_auth_settings = %i[
  openid_connect_enabled openid_connect_discovery_document openid_connect_client_id
  openid_connect_client_secret openid_connect_authorize_scope openid_connect_match_by_email
  openid_connect_allow_association_change openid_connect_overrides_email
  fullmag_orcid_enabled fullmag_orcid_sandbox_mode enable_local_logins enable_local_logins_via_email
]
require_settings!(required_auth_settings)
unless defined?(::FullmagOrcid) && ::FullmagOrcid.respond_to?(:ensure_user_field!)
  raise "discourse-fullmag-orcid plugin is required"
end
expected_discovery = orcid_env == "sandbox" ? "https://sandbox.orcid.org/.well-known/openid-configuration" : "https://orcid.org/.well-known/openid-configuration"
unless orcid_cfg.fetch("provider_name") == "oidc" && discovery_url == expected_discovery &&
       orcid_cfg.fetch("authorize_scope") == "openid" &&
       orcid_cfg.fetch("match_by_email") == false &&
       orcid_cfg.fetch("allow_association_change") == false &&
       orcid_cfg.fetch("overrides_email") == false &&
       auth_cfg.fetch("enable_local_logins") == false &&
       auth_cfg.fetch("enable_local_logins_via_email") == false
  raise "Invalid ORCID-only authentication contract"
end

# 1. Core branding, legal links, and public-read policy
set_required!(:title, "FullMag Community Forum")
set_required!(:site_description, "Computational micromagnetics forum for ORCID-verified researchers: tutorials, Q&A, ideas, and publications.")
set_required!(:contact_email, "mateusz.zelent@amu.edu.pl")
set_optional(:contact_url, manifest.fetch("website_url"))
set_required!(:privacy_policy_url, manifest.fetch("privacy_url"))
set_required!(:tos_url, manifest.fetch("tos_url"))
set_required!(:force_https, true)
set_required!(:login_required, auth_cfg.fetch("login_required"))
set_required!(:allow_new_registrations, auth_cfg.fetch("allow_new_registrations"))
set_required!(:must_approve_users, auth_cfg.fetch("must_approve_users"))

# Configure OIDC before enabling it, and verify the provider before removing local access.
set_required!(:openid_connect_discovery_document, discovery_url)
set_required!(:openid_connect_client_id, orcid_client_id)
set_required!(:openid_connect_client_secret, orcid_client_secret)
set_required!(:openid_connect_authorize_scope, orcid_cfg.fetch("authorize_scope"))
set_optional(:openid_connect_token_scope, orcid_cfg.fetch("token_scope"))
set_required!(:openid_connect_match_by_email, orcid_cfg.fetch("match_by_email"))
set_required!(:openid_connect_allow_association_change, orcid_cfg.fetch("allow_association_change"))
set_required!(:openid_connect_overrides_email, orcid_cfg.fetch("overrides_email"))
set_optional(:openid_connect_claims, "")
set_required!(:fullmag_orcid_sandbox_mode, orcid_env == "sandbox")
set_required!(:fullmag_orcid_enabled, true)
field = ::FullmagOrcid.ensure_user_field!
puts "[orcid] Ensured read-only UserField ##{field.id} (#{field.name})"
set_required!(:openid_connect_enabled, true)

%i[
  enable_discourse_connect enable_passkeys enable_google_oauth2_logins enable_github_logins
  enable_apple_logins enable_facebook_logins enable_twitter_logins enable_discord_logins
  enable_linkedin_oidc_logins enable_yahoo_logins enable_amazon_logins enable_microsoft_logins
].each { |provider_setting| set_optional(provider_setting, false) }

providers = Discourse.enabled_authenticators.map(&:name).uniq
unless providers == ["oidc"]
  raise "Expected only the ORCID OIDC provider; enabled providers: #{providers.join(', ')}"
end
set_required!(:enable_local_logins_via_email, auth_cfg.fetch("enable_local_logins_via_email"))
set_required!(:enable_local_logins, auth_cfg.fetch("enable_local_logins"))

# 3. Bundled scientific formatting, solved Q&A, and optional AI moderation plugins
set_required!(:discourse_math_enabled, true)
set_required!(:discourse_math_provider, "katex")
set_optional(:discourse_math_enable_accessibility, true)
set_required!(:solved_enabled, true)
set_optional(:default_code_lang, "python")
set_optional(:highlighted_languages, "python|cpp|rust|bash|yaml|json|toml|glsl|cmake")

if env_bool("ENABLE_AI_MODERATION", default: false)
  set_required!(:discourse_ai_enabled, true)
else
  set_optional(:discourse_ai_enabled, false)
end

# 4. Provision canonical top-level categories idempotently
system_user = Discourse.system_user
manifest.fetch("categories").each do |spec|
  slug = spec.fetch("slug")
  category = Category.find_by(slug: slug, parent_category_id: nil)
  if category.nil?
    category = Category.new(
      name: spec.fetch("name"),
      slug: slug,
      user: system_user
    )
  end

  category.name = spec.fetch("name")
  category.color = spec.fetch("color")
  category.text_color = spec.fetch("text_color")
  category.position = spec.fetch("position")
  category.description = spec.fetch("description")
  category.topic_template = spec.fetch("topic_template", "")
  category.set_permissions(spec.fetch("permissions"))

  approval_env = spec["require_topic_approval_env"]
  require_approval = approval_env ? env_bool(approval_env, default: false) : false

  if spec.fetch("allow_accepted_answers", false)
    category.custom_fields["enable_accepted_answers"] = "true"
  else
    category.custom_fields.delete("enable_accepted_answers")
  end

  category.save!
  apply_topic_approval!(category, require_approval)
  category.save! if category.changed?
  category.save_custom_fields(true)
  puts "[category] #{category.slug} (#{category.name}) approval=#{require_approval} solved=#{spec['allow_accepted_answers']}"
end

# 5. Optional Discourse Embed allowlist for docs.fullmag.mzelent.pl tutorials (idempotent on/off)
if env_bool("ENABLE_DOCS_EMBED", default: false)
  tutorials_category = Category.find_by(slug: "tutorials", parent_category_id: nil)
  host = EmbeddableHost.find_or_initialize_by(host: "docs.fullmag.mzelent.pl")
  host.allowed_paths = "^/tutorials/.*"
  host.category_id = tutorials_category&.id
  host.save!
  puts "[embed] Enabled EmbeddableHost for docs.fullmag.mzelent.pl (/tutorials/*)"
else
  existing = EmbeddableHost.find_by(host: "docs.fullmag.mzelent.pl")
  if existing
    existing.destroy!
    puts "[embed] Disabled and removed EmbeddableHost for docs.fullmag.mzelent.pl"
  end
end

puts "FullMag Discourse provisioning completed (#{orcid_env} ORCID OIDC)."
