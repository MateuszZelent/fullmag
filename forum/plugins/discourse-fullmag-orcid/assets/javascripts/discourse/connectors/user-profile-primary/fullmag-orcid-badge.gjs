import FullmagOrcidBadge from "../../components/fullmag-orcid-badge";

export default <template>
  <div class="fm-orcid-profile-row">
    <FullmagOrcidBadge
      @orcidId={{@outletArgs.model.orcid_id}}
      @orcidUrl={{@outletArgs.model.orcid_url}}
    />
  </div>
</template>;
