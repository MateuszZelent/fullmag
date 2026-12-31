import FullmagOrcidBadge from "../../components/fullmag-orcid-badge";

export default <template>
  <FullmagOrcidBadge
    @orcidId={{@outletArgs.user.orcid_id}}
    @orcidUrl={{@outletArgs.user.orcid_url}}
  />
</template>;
