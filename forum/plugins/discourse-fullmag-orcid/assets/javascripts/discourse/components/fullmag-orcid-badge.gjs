import Component from "@glimmer/component";
import { i18n } from "discourse-i18n";

export default class FullmagOrcidBadge extends Component {
  get orcidId() {
    return this.args.orcidId || null;
  }

  get orcidUrl() {
    return this.args.orcidUrl || null;
  }

  get isCompact() {
    return Boolean(this.args.compact);
  }

  get linkTitle() {
    return i18n("fullmag_orcid.profile_link_title", { orcid_id: this.orcidId });
  }

  get ariaLabel() {
    return `${i18n("fullmag_orcid.badge_label")}: ${this.orcidId}`;
  }

  <template>
    {{#if this.orcidId}}
      {{#if this.orcidUrl}}
        <a
          class="fm-orcid-badge {{if this.isCompact 'fm-orcid-badge--compact'}}"
          href={{this.orcidUrl}}
          target="_blank"
          rel="noopener noreferrer"
          title={{this.linkTitle}}
          aria-label={{this.ariaLabel}}
        >
          <svg
            class="fm-orcid-badge__icon"
            viewBox="0 0 256 256"
            width="16"
            height="16"
            aria-hidden="true"
          >
            <circle cx="128" cy="128" r="120" fill="#A6CE39" />
            <path
              fill="#FFFFFF"
              d="M86.3 186.2H70.9V79.1h15.4v107.1zM108.9 79.1h41.6c39.6 0 57 28.3 57 53.6 0 27.5-21.5 53.6-56.8 53.6h-41.8V79.1zm15.4 93.3h24.5c34.9 0 42.9-26.5 42.9-39.7 0-21.5-13.7-39.7-43.7-39.7h-23.7v79.4zM88.7 56.8c0 5.5-4.5 10.1-10.1 10.1s-10.1-4.6-10.1-10.1c0-5.6 4.5-10.1 10.1-10.1s10.1 4.6 10.1 10.1z"
            />
          </svg>
          <span class="fm-orcid-badge__id">{{this.orcidId}}</span>
        </a>
      {{/if}}
    {{/if}}
  </template>
}
