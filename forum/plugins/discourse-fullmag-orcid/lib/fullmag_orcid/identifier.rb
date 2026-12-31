# frozen_string_literal: true

module FullmagOrcid
  # Pure-Ruby ORCID identifier parser, ISO 7064 Mod 11-2 checksum validator,
  # and canonical URL formatter. Has no Rails/Discourse runtime dependencies so
  # it can be unit-tested directly offline.
  module Identifier
    PATTERN = /\A(\d{4}-\d{4}-\d{4}-\d{3}[\dX])\z/
    ALLOWED_HOSTS = {
      production: "orcid.org",
      sandbox: "sandbox.orcid.org"
    }.freeze

    module_function

    # Extracts a canonical ORCID iD ("0000-0001-7843-611X") from either a bare
    # identifier or an https://orcid.org/... (or sandbox.orcid.org/...) URI.
    # Returns nil if the format, host, or ISO 7064 Mod 11-2 checksum is invalid.
    def extract(raw, allow_sandbox: false)
      return nil unless raw.is_a?(String)

      trimmed = raw.strip
      return nil if trimmed.empty?

      candidate =
        if trimmed.start_with?("https://", "http://")
          extract_from_uri(trimmed, allow_sandbox: allow_sandbox)
        else
          trimmed.upcase
        end

      return nil unless candidate && PATTERN.match?(candidate)
      return nil unless valid_checksum?(candidate)

      candidate
    end

    def valid?(raw, allow_sandbox: false)
      !extract(raw, allow_sandbox: allow_sandbox).nil?
    end

    # Computes the official ORCID ISO 7064 (MOD 11-2) check digit for the first
    # 15 digits of a normalized ORCID iD.
    def expected_check_digit(orcid_id)
      digits = orcid_id.delete("-")
      return nil unless digits.length == 16 && digits[0, 15].match?(/\A\d{15}\z/)

      total = 0
      digits[0, 15].each_char do |ch|
        total = (total + ch.to_i) * 2
      end
      remainder = total % 11
      result = (12 - remainder) % 11
      result == 10 ? "X" : result.to_s
    end

    def valid_checksum?(orcid_id)
      return false unless orcid_id.is_a?(String) && PATTERN.match?(orcid_id)

      expected = expected_check_digit(orcid_id)
      !expected.nil? && orcid_id[-1] == expected
    end

    def profile_url(orcid_id, sandbox: false)
      normalized = extract(orcid_id, allow_sandbox: sandbox)
      return nil unless normalized

      host = sandbox ? ALLOWED_HOSTS[:sandbox] : ALLOWED_HOSTS[:production]
      "https://#{host}/#{normalized}"
    end

    def extract_from_uri(uri_string, allow_sandbox: false)
      # Reject query strings, fragments, whitespace, or extra path segments.
      match = %r{\Ahttps://([^/]+)/([^/?#]+)\z}.match(uri_string)
      return nil unless match

      host = match[1].downcase
      allowed = allow_sandbox ? ALLOWED_HOSTS.values : [ALLOWED_HOSTS[:production]]
      return nil unless allowed.include?(host)

      match[2].upcase
    end
    private_class_method :extract_from_uri
  end
end
