import FullmagOrcidBadge from "../../components/fullmag-orcid-badge";

export default <template>
  {{#if @outletArgs.model.orcid_id}}
    <div class="fm-orcid-profile-row">
      <FullmagOrcidBadge
        @orcidId={{@outletArgs.model.orcid_id}}
        @orcidUrl={{@outletArgs.model.orcid_url}}
      />
    </div>
  {{/if}}
</template>;
