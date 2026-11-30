select id, is_obsolete, doi
from mcp.reference_doi
where normalized_doi = lower($1)
order by is_obsolete, id
