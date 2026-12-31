import { apiInitializer } from "discourse/lib/api";
import FullmagOrcidBadge from "../components/fullmag-orcid-badge";

const PostOrcidBadge = <template>
  <FullmagOrcidBadge
    @orcidId={{@post.user_orcid_id}}
    @orcidUrl={{@post.user_orcid_url}}
    @compact={{true}}
  />
</template>;

export default apiInitializer("1.30.0", (api) => {
  const siteSettings = api.container.lookup("service:site-settings");
  if (!siteSettings?.fullmag_orcid_enabled) {
    return;
  }

  if (typeof api.registerValueTransformer === "function") {
    api.registerValueTransformer(
      "post-meta-data-infos",
      ({ value: metadata, context: { post, metaDataInfoKeys } }) => {
        if (!post?.user_orcid_id || !post?.user_orcid_url) {
          return;
        }
        metadata.add("fullmag-orcid-badge", PostOrcidBadge, {
          after: metaDataInfoKeys?.USERNAME,
        });
      }
    );
  }
});
