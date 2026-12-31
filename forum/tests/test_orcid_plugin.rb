# frozen_string_literal: true

require "minitest/autorun"
require_relative "../plugins/discourse-fullmag-orcid/lib/fullmag_orcid/identifier"

class TestFullmagOrcidIdentifier < Minitest::Test
  FULLMAG_AUTHORS = [
    "0000-0001-7843-611X", # Mateusz Zelent
    "0000-0002-1948-0652", # Mateusz Gołębiewski
    "0000-0003-1201-3071", # Uladzislau Makartsou
    "0000-0002-0163-8634"  # Philipp Pirro
  ].freeze

  def test_accepts_all_canonical_fullmag_author_orcid_ids
    FULLMAG_AUTHORS.each do |orcid|
      assert_equal orcid, FullmagOrcid::Identifier.extract(orcid)
      assert FullmagOrcid::Identifier.valid?(orcid)
      assert_equal "https://orcid.org/#{orcid}", FullmagOrcid::Identifier.profile_url(orcid)
    end
  end

  def test_normalizes_lowercase_x_and_production_urls
    assert_equal "0000-0001-7843-611X", FullmagOrcid::Identifier.extract(" 0000-0001-7843-611x ")
    assert_equal(
      "0000-0001-7843-611X",
      FullmagOrcid::Identifier.extract("https://orcid.org/0000-0001-7843-611X")
    )
    assert_equal(
      "0000-0001-7843-611X",
      FullmagOrcid::Identifier.extract("https://ORCID.ORG/0000-0001-7843-611x")
    )
  end

  def test_sandbox_urls_require_explicit_opt_in
    sandbox_uri = "https://sandbox.orcid.org/0000-0001-7843-611X"
    assert_nil FullmagOrcid::Identifier.extract(sandbox_uri)
    assert_equal(
      "0000-0001-7843-611X",
      FullmagOrcid::Identifier.extract(sandbox_uri, allow_sandbox: true)
    )
    assert_equal(
      "https://sandbox.orcid.org/0000-0001-7843-611X",
      FullmagOrcid::Identifier.profile_url("0000-0001-7843-611X", sandbox: true)
    )
  end

  def test_rejects_invalid_checksums_hosts_schemes_and_injection_attempts
    invalid_inputs = [
      nil,
      "",
      "   ",
      "0000-0001-7843-6110", # wrong check digit (should be X)
      "0000-0002-1948-0653", # wrong check digit (should be 2)
      "0000-0001-7843-611",  # too short
      "000000017843611X",    # missing hyphens
      "http://orcid.org/0000-0001-7843-611X", # non-HTTPS
      "https://evil.example/0000-0001-7843-611X",
      "https://orcid.org/0000-0001-7843-611X?next=https://evil.example",
      "https://orcid.org/0000-0001-7843-611X/extra",
      "javascript:alert(1)",
      "<script>alert(1)</script>"
    ]

    invalid_inputs.each do |value|
      assert_nil FullmagOrcid::Identifier.extract(value, allow_sandbox: true), "Expected #{value.inspect} to be rejected"
      refute FullmagOrcid::Identifier.valid?(value, allow_sandbox: true)
    end
  end
end
